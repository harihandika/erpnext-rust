//! `get_item_details` (`erpnext/stock/get_item_details.py`): nilai baris item transaksi saat item dipilih: nama,
//! gudang, akun pendapatan/biaya/diskon, cost center, satuan dan faktor konversi, template pajak item dan
//! `item_tax_rate`, kode item pihak, harga dari Price List (`Item Price`), stok gudang (`Bin`), valuasi untuk
//! penawaran/order, tanggal jadwal dari lead time.
//!
//! Argumen (`ItemDetailsCtx` Python) dan dokumen dalam bentuk JSON ([`crate::value`]); hasilnya objek JSON yang
//! digabungkan ke baris item oleh pemanggil.
//!
//! Pricing Rule diterapkan di akhir ([`crate::pricing_rule`]); saran dari aturan (`msgprint`) ada di
//! `pricing_rule_messages` hasil.
//!
//! Belum: blanket order, POS Profile, serial/batch otomatis (`update_stock`), pencarian item dari barcode/serial, harga terkunci dari dokumen sumber
//! (`maintain_same_rate`), rate pembelian terakhir (`item_last_purchase_rate`, `get_last_purchase_details`),
//! deferred revenue/expense (`calculate_service_end_date`), akun aset tetap, versi Product Bundle untuk valuasi,
//! `insert_item_price` otomatis, `get_fetch_values` template pajak, dan cek izin pemanggil
//! (`check_permission`, `validate_pricing_context`, `require_user_permission`).

use std::cmp::Ordering;
use std::collections::HashMap;

use frappe_core::dates::{add_days, formatdate, iso};
use frappe_core::float::py_repr;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{self, Map, Value};
use frappe_core::{Ctx, Error, Result, nestedset, permissions};

use crate::exchange::{Side, get_exchange_rate};
use crate::pricing_rule::{Options as PricingOptions, get_pricing_rule_for_item};
use crate::value::{
    date, document, flag, float, int, put, record, round, rows, set, setting, setting_flag, text, throw,
    to_float, truthy,
};

/// `sales_doctypes`.
pub const SALES_DOCTYPES: [&str; 5] = [
    "Quotation",
    "Sales Order",
    "Delivery Note",
    "Sales Invoice",
    "POS Invoice",
];
/// `purchase_doctypes`.
pub const PURCHASE_DOCTYPES: [&str; 5] = [
    "Material Request",
    "Supplier Quotation",
    "Purchase Order",
    "Purchase Receipt",
    "Purchase Invoice",
];
/// Penanda akun pajak yang tidak berlaku untuk item di `item_tax_rate`.
pub const NOT_APPLICABLE_TAX: &str = "N/A";

/// `child_table_fields + default_fields` Frappe: dibuang dari hasil.
const STANDARD_FIELDS: [&str; 11] = [
    "parent",
    "parentfield",
    "parenttype",
    "doctype",
    "name",
    "owner",
    "creation",
    "modified",
    "modified_by",
    "docstatus",
    "idx",
];

fn get(v: &Value, key: &str) -> Value {
    v.get(key).cloned().unwrap_or(Value::Null)
}

fn owned(v: &Value, key: &str) -> Option<String> {
    set(v, key).map(str::to_string)
}

/// `a or b` Python atas nilai field.
fn either(a: Value, b: Value) -> Value {
    if truthy(Some(&a)) { a } else { b }
}

/// Nilai teks pertama yang terisi dari `(objek, field)`.
fn first_set(candidates: &[(&Value, &str)]) -> Option<String> {
    candidates.iter().find_map(|(v, k)| owned(v, k))
}

fn empty() -> Value {
    Value::Object(Map::new())
}

fn merge(into: &mut Value, from: Value) {
    if let (Some(into), Value::Object(from)) = (into.as_object_mut(), from) {
        into.extend(from);
    }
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

/// `frappe.get_precision(doctype, field)` untuk field angka non-mata-uang: presisi float sistem bila DocType atau
/// field tidak dikenal.
fn float_precision(ctx: &Ctx<'_>, doctype: &str, field: &str) -> u32 {
    if ctx.registry.has(doctype) {
        if let Some(df) = ctx.doctype(doctype).ok().and_then(|m| m.field(field)) {
            return ctx.numbers.precision(df);
        }
    }
    ctx.numbers.float_precision.filter(|p| *p > 0).unwrap_or(3)
}

fn today(ctx: &Ctx<'_>) -> NaiveDate {
    ctx.now().date()
}

fn company_value(ctx: &mut Ctx<'_>, company: &str, field: &str) -> Result<Option<String>> {
    Ok(record(ctx, "Company", company)?.and_then(|c| owned(&c, field)))
}

fn company_currency(ctx: &mut Ctx<'_>, company: &str) -> Result<String> {
    Ok(company_value(ctx, company, "default_currency")?.unwrap_or_default())
}

/// `set_transaction_type`: `selling`/`buying` menurut DocType transaksi, atau ada tidaknya customer.
pub fn set_transaction_type(args: &mut Value) {
    if matches!(text(args, "transaction_type"), "buying" | "selling") {
        return;
    }
    let doctype = text(args, "doctype");
    let kind = if [
        "Opportunity",
        "Quotation",
        "Sales Order",
        "Delivery Note",
        "Sales Invoice",
    ]
    .contains(&doctype)
    {
        "selling"
    } else if PURCHASE_DOCTYPES.contains(&doctype) || set(args, "customer").is_none() {
        "buying"
    } else {
        "selling"
    };
    put(args, "transaction_type", kind);
}

/// `frappe.get_cached_doc("Item", item_code)`.
pub fn load_item(ctx: &mut Ctx<'_>, item_code: &str) -> Result<Value> {
    document(ctx, "Item", item_code)?.ok_or_else(|| Error::not_found("Item", item_code))
}

/// `validate_end_of_life(item_code, end_of_life, disabled)`.
pub fn validate_end_of_life(ctx: &Ctx<'_>, item: &Value) -> Result<()> {
    let name = text(item, "name");
    if let Some(end) = date(item, "end_of_life") {
        if end <= today(ctx) {
            return throw(format!(
                "Item {name} has reached its end of life on {}",
                formatdate(end)
            ));
        }
    }
    if flag(item, "disabled") {
        return throw(format!("Item {name} is disabled"));
    }
    Ok(())
}

/// `validate_item_details`: company wajib, item aktif, bukan template varian, item subkontrak non-stok.
pub fn validate_item_details(ctx: &Ctx<'_>, args: &Value, item: &Value) -> Result<()> {
    if set(args, "company").is_none() {
        return throw("Please specify Company");
    }
    validate_end_of_life(ctx, item)?;
    let name = text(item, "name");
    if flag(item, "has_variants") {
        return throw(format!(
            "Item {name} is a template, please select one of its variants"
        ));
    }
    if text(args, "doctype") != "Material Request"
        && flag(args, "is_subcontracted")
        && flag(item, "is_stock_item")
    {
        return throw(format!("Item {name} must be a Non-Stock Item"));
    }
    Ok(())
}

/// Baris `Item Default` milik `company` dari tabel `table` dokumen, tanpa `name`; objek kosong bila tidak ada.
fn defaults_row(doc: &Value, table: &str, company: &str) -> Value {
    rows(doc, table)
        .iter()
        .find(|r| text(r, "company") == company)
        .and_then(Value::as_object)
        .map_or_else(empty, |row| {
            let mut row = row.clone();
            row.remove("name");
            Value::Object(row)
        })
}

/// `get_item_defaults(item_code, company)`: field Item ditimpa baris Item Default milik company.
pub fn get_item_defaults(item: &Value, company: &str) -> Value {
    let mut out = item.clone();
    for row in rows(item, "item_defaults") {
        if text(row, "company") == company {
            if let Some(row) = row.as_object() {
                let mut row = row.clone();
                row.remove("name");
                merge(&mut out, Value::Object(row));
            }
        }
    }
    out
}

/// `get_item_group_defaults(item, company)`.
pub fn get_item_group_defaults(ctx: &mut Ctx<'_>, item: &Value, company: &str) -> Result<Value> {
    Ok(document(ctx, "Item Group", text(item, "item_group"))?
        .map_or_else(empty, |g| defaults_row(&g, "item_group_defaults", company)))
}

/// `get_brand_defaults(item, company)`.
pub fn get_brand_defaults(ctx: &mut Ctx<'_>, item: &Value, company: &str) -> Result<Value> {
    Ok(document(ctx, "Brand", text(item, "brand"))?
        .map_or_else(empty, |b| defaults_row(&b, "brand_defaults", company)))
}

/// Default item, Item Group, dan Brand untuk company transaksi.
#[derive(Debug, Clone)]
pub struct Defaults {
    /// `get_item_defaults`.
    pub item: Value,
    /// `get_item_group_defaults`.
    pub group: Value,
    /// `get_brand_defaults`.
    pub brand: Value,
}

impl Defaults {
    /// Default ketiga sumber untuk `item` dan `company`.
    pub fn load(ctx: &mut Ctx<'_>, item: &Value, company: &str) -> Result<Defaults> {
        Ok(Defaults {
            item: get_item_defaults(item, company),
            group: get_item_group_defaults(ctx, item, company)?,
            brand: get_brand_defaults(ctx, item, company)?,
        })
    }

    /// `item.get(f) or item_group.get(f) or brand.get(f)`.
    fn first(&self, field: &str) -> Option<String> {
        first_set(&[(&self.item, field), (&self.group, field), (&self.brand, field)])
    }
}

/// `has_user_permission` untuk satu Warehouse (versi sederhana): tanpa User Permission Warehouse yang berlaku
/// semua gudang boleh; selain itu gudang harus termasuk dokumen yang diizinkan (turunan pohon ikut).
fn warehouse_permitted(perms: &permissions::UserPermissions, warehouse: &str) -> bool {
    let allowed: Vec<_> = perms
        .get("Warehouse")
        .into_iter()
        .flatten()
        .filter(|p| p.applicable_for.is_empty() || p.applicable_for == "Warehouse")
        .collect();
    allowed.is_empty() || allowed.iter().any(|p| p.doc == warehouse)
}

/// `erpnext._is_within_user_permissions("Warehouse", name)`.
fn is_within_warehouse_permissions(ctx: &mut Ctx<'_>, warehouse: Option<&str>) -> Result<bool> {
    let Some(warehouse) = warehouse.filter(|w| !w.is_empty()) else {
        return Ok(false);
    };
    if ctx.registry.has("Warehouse") && record(ctx, "Warehouse", warehouse)?.is_none() {
        return Ok(false);
    }
    let perms = permissions::user_permissions(ctx)?;
    Ok(warehouse_permitted(&perms, warehouse))
}

/// `get_accessible_warehouse(*warehouses)`: gudang pertama yang diizinkan User Permission pengguna.
pub fn get_accessible_warehouse(ctx: &mut Ctx<'_>, warehouses: &[Option<String>]) -> Result<Option<String>> {
    let candidates: Vec<&String> = warehouses.iter().flatten().filter(|w| !w.is_empty()).collect();
    let perms = permissions::user_permissions(ctx)?;
    if perms.get("Warehouse").is_none_or(Vec::is_empty) {
        return Ok(candidates.first().map(|w| (*w).clone()));
    }
    Ok(candidates
        .into_iter()
        .find(|w| warehouse_permitted(&perms, w))
        .cloned())
}

/// `get_item_warehouse_`: gudang baris dari `set_warehouse`, default item/grup/brand, lalu default Company.
pub fn get_item_warehouse(
    ctx: &mut Ctx<'_>,
    args: &Value,
    defaults: &Defaults,
    overwrite_warehouse: bool,
) -> Result<Option<String>> {
    let warehouse = if overwrite_warehouse || set(args, "warehouse").is_none() {
        match owned(args, "set_warehouse") {
            Some(w) => Some(w),
            None => {
                let candidates = [
                    owned(&defaults.item, "default_warehouse"),
                    owned(&defaults.group, "default_warehouse"),
                    owned(&defaults.brand, "default_warehouse"),
                ];
                get_accessible_warehouse(ctx, &candidates)?.or_else(|| owned(args, "warehouse"))
            }
        }
    } else {
        owned(args, "warehouse")
    };
    if warehouse.is_none() {
        if let Some(company) = set(args, "company") {
            let default = company_value(ctx, company, "default_warehouse")?;
            return get_accessible_warehouse(ctx, &[default]);
        }
    }
    Ok(warehouse)
}

/// `get_default_expense_account`: akun HPP untuk faktur/surat jalan penjualan, selain itu akun biaya default.
fn default_expense_account(ctx: &mut Ctx<'_>, args: &Value, d: &Defaults) -> Result<Option<String>> {
    if matches!(text(args, "doctype"), "Sales Invoice" | "Delivery Note") {
        let cogs = match d.first("default_cogs_account") {
            Some(a) => Some(a),
            None => company_value(ctx, text(args, "company"), "default_expense_account")?,
        };
        if cogs.is_some() {
            return Ok(cogs);
        }
    }
    Ok(d.first("expense_account")
        .or_else(|| owned(args, "expense_account")))
}

/// `get_default_cost_center(ctx, item, item_group, brand)`.
fn default_cost_center(ctx: &mut Ctx<'_>, args: &Value, d: &Defaults) -> Result<Option<String>> {
    let company = owned(args, "company");
    let mut cost_center = None;
    if let Some(project) = set(args, "project") {
        cost_center = record(ctx, "Project", project)?.and_then(|p| owned(&p, "cost_center"));
    }
    // `item and item_group and brand`: dict default grup/brand kosong bernilai salah di Python
    let all_defaults = truthy(Some(&d.item)) && truthy(Some(&d.group)) && truthy(Some(&d.brand));
    if cost_center.is_none() && all_defaults {
        cost_center = if set(args, "customer").is_some() {
            d.first("selling_cost_center")
        } else {
            d.first("buying_cost_center")
        };
    } else if cost_center.is_none() && set(args, "item_code").is_some() && company.is_some() {
        for data in [&d.item, &d.group, &d.brand] {
            let selling = owned(data, "selling_cost_center");
            let buying = owned(data, "buying_cost_center");
            if selling.is_some() || buying.is_some() {
                if set(args, "customer").is_some() && selling.is_some() {
                    return Ok(selling);
                }
                if set(args, "supplier").is_some() && buying.is_some() {
                    return Ok(buying);
                }
                return Ok(selling.or(buying));
            }
        }
    }
    if cost_center.is_none() {
        cost_center = owned(args, "cost_center");
    }
    if let (Some(company), Some(cc)) = (&company, &cost_center) {
        let cc_company = record(ctx, "Cost Center", cc)?.and_then(|r| owned(&r, "company"));
        if cc_company.as_deref() != Some(company.as_str()) {
            return Ok(None);
        }
    }
    if cost_center.is_none() {
        if let Some(company) = &company {
            cost_center = company_value(ctx, company, "cost_center")?;
        }
    }
    Ok(cost_center)
}

/// `get_uom_conv_factor(uom, stock_uom)`: faktor dari `UOM Conversion Factor` (langsung, kebalikan, atau lewat
/// satuan perantara dalam kategori yang sama).
pub fn get_uom_conv_factor(ctx: &mut Ctx<'_>, uom: &str, stock_uom: &str) -> Result<Option<f64>> {
    if uom == stock_uom {
        return Ok(Some(1.0));
    }
    const TABLE: &str = "UOM Conversion Factor";
    if !ctx.registry.has(TABLE) {
        return Ok(None);
    }
    let precision = float_precision(ctx, TABLE, "value");
    let exact = ctx.store.find(
        TABLE,
        &[("to_uom", Value::from(stock_uom)), ("from_uom", Value::from(uom))],
    )?;
    if let Some(v) = exact
        .iter()
        .map(|r| r.get("value").map_or(0.0, to_float))
        .find(|v| *v > 0.0)
    {
        return Ok(Some(v));
    }
    let inverse = ctx.store.find(
        TABLE,
        &[("to_uom", Value::from(uom)), ("from_uom", Value::from(stock_uom))],
    )?;
    if let Some(v) = inverse
        .iter()
        .map(|r| r.get("value").map_or(0.0, to_float))
        .find(|v| *v > 0.0)
    {
        return Ok(Some(round(ctx, 1.0 / v, precision)));
    }
    let all: Vec<Value> = ctx
        .store
        .find(TABLE, &[])?
        .into_iter()
        .map(Value::Object)
        .collect();
    let value = via_shared_uom(&all, "from_uom", "to_uom", stock_uom, uom)
        .or_else(|| via_shared_uom(&all, "to_uom", "from_uom", uom, stock_uom));
    Ok(value.map(|v| round(ctx, v, precision)))
}

/// `_get_conv_factor_via_shared_uom`: `first.value / second.value` untuk pasangan yang berbagi `shared` dan kategori,
/// urut nama baris pertama lalu kedua.
fn via_shared_uom(
    all: &[Value],
    shared: &str,
    other: &str,
    first_uom: &str,
    second_uom: &str,
) -> Option<f64> {
    let mut best: Option<(&str, &str, f64)> = None;
    for first in all
        .iter()
        .filter(|r| text(r, other) == first_uom && float(r, "value") > 0.0)
    {
        for second in all
            .iter()
            .filter(|r| text(r, other) == second_uom && float(r, "value") > 0.0)
        {
            if text(first, shared) != text(second, shared)
                || text(first, "category") != text(second, "category")
            {
                continue;
            }
            let key = (text(first, "name"), text(second, "name"));
            if best.is_none_or(|(a, b, _)| key < (a, b)) {
                best = Some((key.0, key.1, float(first, "value") / float(second, "value")));
            }
        }
    }
    best.map(|(_, _, v)| v)
}

/// `get_conversion_factor(item_code, uom, throw_if_missing)`: faktor dari tabel UOM item (atau templatnya bila
/// satuan stoknya sama), lalu konversi umum; 1 bila tidak ditemukan.
pub fn get_conversion_factor(
    ctx: &mut Ctx<'_>,
    item_code: &str,
    uom: &str,
    throw_if_missing: bool,
) -> Result<f64> {
    let Some(item) = record(ctx, "Item", item_code)? else {
        return Ok(1.0);
    };
    let stock_uom = text(&item, "stock_uom").to_string();
    if uom == stock_uom {
        return Ok(1.0);
    }
    let mut codes = vec![item_code.to_string()];
    codes.extend(owned(&item, "variant_of"));
    let mut found: Vec<(i64, f64)> = Vec::new();
    for code in &codes {
        let parent = if code == item_code {
            Some(item.clone())
        } else {
            record(ctx, "Item", code)?
        };
        let Some(parent) = parent.filter(|p| text(p, "stock_uom") == stock_uom) else {
            continue;
        };
        if !ctx.registry.has("UOM Conversion Detail") {
            continue;
        }
        let filters = [
            ("parenttype", Value::from("Item")),
            ("parent", Value::from(code.as_str())),
            ("uom", Value::from(uom)),
        ];
        for row in ctx.store.find("UOM Conversion Detail", &filters)? {
            found.push((
                int(&parent, "has_variants"),
                row.get("conversion_factor").map_or(0.0, to_float),
            ));
        }
    }
    found.sort_by_key(|(has_variants, _)| *has_variants);
    let factor = match found.first() {
        Some((_, f)) => Some(*f),
        None => get_uom_conv_factor(ctx, uom, &stock_uom)?,
    }
    .unwrap_or(0.0);
    if throw_if_missing && factor == 0.0 && flag(&item, "is_stock_item") {
        return throw(format!("UOM {uom} has no conversion factor in Item {item_code}."));
    }
    Ok(if factor == 0.0 { 1.0 } else { factor })
}

/// `get_basic_details(ctx, item, overwrite_warehouse)`: nilai dasar baris; `args` ikut diubah (uom, stock_uom,
/// conversion_factor, stock_qty) seperti `ctx` Python.
pub fn get_basic_details(
    ctx: &mut Ctx<'_>,
    args: &mut Value,
    item: &Value,
    overwrite_warehouse: bool,
) -> Result<Value> {
    let company = text(args, "company").to_string();
    let doctype = text(args, "doctype").to_string();
    let d = Defaults::load(ctx, item, &company)?;
    let warehouse = get_item_warehouse(ctx, args, &d, overwrite_warehouse)?;

    if doctype == "Material Request" && set(args, "material_request_type").is_none() {
        let kind = record(ctx, "Material Request", text(args, "name"))?
            .map_or(Value::Null, |r| get(&r, "material_request_type"));
        put(args, "material_request_type", kind);
    }

    let mut expense_account: Option<String> = None;
    if doctype == "Delivery Note"
        && flag(args, "is_stock_item")
        && !flag(args, "is_fixed_asset")
        && !flag(args, "is_subcontracted")
    {
        if let Some(c) = record(ctx, "Company", &company)? {
            if flag(&c, "enable_stock_delivered_but_not_billed")
                && !(flag(args, "is_return") && flag(&c, "disable_sdbnb_in_sr"))
            {
                expense_account = owned(&c, "stock_delivered_but_not_billed").or(expense_account);
            }
        }
    }

    if set(args, "uom").is_none() {
        let is_purchase = matches!(
            doctype.as_str(),
            "Purchase Order" | "Purchase Receipt" | "Purchase Invoice" | "Supplier Quotation"
        ) || (doctype == "Material Request"
            && text(args, "material_request_type") == "Purchase");
        let uom = if SALES_DOCTYPES.contains(&doctype.as_str()) {
            first_set(&[(item, "sales_uom"), (item, "stock_uom")])
        } else if is_purchase {
            first_set(&[(item, "purchase_uom"), (item, "stock_uom")])
        } else {
            owned(item, "stock_uom")
        };
        put(args, "uom", uom.map_or(Value::Null, Value::from));
    }
    put(args, "stock_uom", get(item, "stock_uom"));

    if let Some(batch) = set(args, "batch_no") {
        let batch_item = record(ctx, "Batch", batch)?.and_then(|b| owned(&b, "item"));
        if batch_item.as_deref() != Some(text(item, "name")) {
            put(args, "batch_no", "");
        }
    }

    let income_account = d
        .first("income_account")
        .or_else(|| owned(args, "income_account"));
    let expense_account = match expense_account {
        Some(a) => Some(a),
        None => default_expense_account(ctx, args, &d)?,
    };
    let discount_account = d
        .first("default_discount_account")
        .or_else(|| owned(args, "discount_account"));
    let provisional = d
        .first("default_provisional_account")
        .or_else(|| owned(args, "default_provisional_account"));
    let cost_center = default_cost_center(ctx, args, &d)?;
    let opt = |v: Option<String>| v.map_or(Value::Null, Value::from);
    let qty = match float(args, "qty") {
        q if q != 0.0 => q,
        _ => 1.0,
    };
    let in_invoice = matches!(doctype.as_str(), "Sales Invoice" | "Purchase Invoice");

    let mut out = Map::new();
    let mut set_out = |k: &str, v: Value| {
        out.insert(k.to_string(), v);
    };
    set_out("item_code", get(item, "name"));
    set_out("item_name", get(item, "item_name"));
    set_out("description", Value::from(text(item, "description").trim()));
    set_out("image", Value::from(text(item, "image").trim()));
    set_out("warehouse", opt(warehouse));
    set_out("income_account", opt(income_account));
    set_out("expense_account", opt(expense_account));
    set_out("discount_account", opt(discount_account));
    set_out("provisional_expense_account", opt(provisional));
    set_out("cost_center", opt(cost_center));
    set_out("has_serial_no", get(item, "has_serial_no"));
    set_out("has_batch_no", get(item, "has_batch_no"));
    set_out("batch_no", get(args, "batch_no"));
    set_out("uom", get(args, "uom"));
    set_out("stock_uom", get(item, "stock_uom"));
    set_out(
        "min_order_qty",
        if doctype == "Material Request" {
            Value::from(float(item, "min_order_qty"))
        } else {
            Value::from("")
        },
    );
    set_out("qty", Value::from(qty));
    set_out("stock_qty", Value::from(qty));
    for field in [
        "price_list_rate",
        "base_price_list_rate",
        "rate",
        "base_rate",
        "amount",
        "base_amount",
        "net_rate",
        "net_amount",
        "discount_percentage",
    ] {
        set_out(field, Value::from(0.0));
    }
    set_out("discount_amount", Value::from(float(args, "discount_amount")));
    set_out(
        "update_stock",
        if in_invoice {
            get(args, "update_stock")
        } else {
            Value::from(0)
        },
    );
    set_out("delivered_by_supplier", get(item, "delivered_by_supplier"));
    set_out("is_fixed_asset", get(item, "is_fixed_asset"));
    set_out(
        "last_purchase_rate",
        if doctype == "Purchase Order" {
            Value::from(float(item, "last_purchase_rate"))
        } else {
            Value::from(0)
        },
    );
    set_out("transaction_date", get(args, "transaction_date"));
    set_out("against_blanket_order", get(args, "against_blanket_order"));
    set_out("bom_no", get(item, "default_bom"));
    set_out("weight_per_unit", {
        let w = float(args, "weight_per_unit");
        Value::from(if w != 0.0 {
            w
        } else {
            float(item, "weight_per_unit")
        })
    });
    set_out(
        "weight_uom",
        either(get(args, "weight_uom"), get(item, "weight_uom")),
    );
    set_out("grant_commission", get(item, "grant_commission"));
    let mut out = Value::Object(out);

    if !flag(item, "is_stock_item") && set(&out, "expense_account").is_none() {
        let service = company_value(ctx, &company, "service_expense_account")?;
        put(&mut out, "expense_account", opt(service));
    }
    if let Some(supplier) = d.first("default_supplier") {
        put(&mut out, "supplier", supplier);
    }

    let uom = text(args, "uom").to_string();
    let conversion_factor = if text(item, "stock_uom") == uom {
        1.0
    } else {
        match float(args, "conversion_factor") {
            f if f != 0.0 => f,
            _ => get_conversion_factor(ctx, text(item, "name"), &uom, true)?,
        }
    };
    put(&mut out, "conversion_factor", conversion_factor);
    put(args, "conversion_factor", conversion_factor);
    let stock_qty = round(
        ctx,
        qty * conversion_factor,
        float_precision(ctx, &format!("{doctype} Item"), "stock_qty"),
    );
    put(&mut out, "stock_qty", stock_qty);
    put(args, "stock_qty", stock_qty);

    let perpetual = record(ctx, "Company", &company)?.is_some_and(|c| flag(&c, "enable_perpetual_inventory"));
    let receipt =
        doctype == "Purchase Receipt" || (doctype == "Purchase Invoice" && flag(args, "update_stock"));
    let expense_field = if flag(item, "is_stock_item") && perpetual && receipt {
        "stock_received_but_not_billed"
    } else {
        "default_expense_account"
    };
    if set(&out, "income_account").is_none() {
        let v = company_value(ctx, &company, "default_income_account")?;
        put(&mut out, "income_account", opt(v));
    }
    if set(&out, "expense_account").is_none() {
        let v = company_value(ctx, &company, expense_field)?;
        put(&mut out, "expense_account", opt(v));
    }
    if set(&out, "cost_center").is_none() {
        let v = company_value(ctx, &company, "cost_center")?;
        put(&mut out, "cost_center", opt(v));
    }
    for field in ["item_name", "item_group", "brand", "stock_uom"] {
        put(&mut out, field, get(item, field));
    }

    if let Some(manufacturer) = set(args, "manufacturer") {
        let filters = [
            ("item_code", Value::from(text(item, "name"))),
            ("manufacturer", Value::from(manufacturer)),
        ];
        let part_no = if ctx.registry.has("Item Manufacturer") {
            ctx.store
                .find("Item Manufacturer", &filters)?
                .first()
                .and_then(|r| r.get("manufacturer_part_no"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        } else {
            None
        };
        match part_no {
            Some(p) => put(&mut out, "manufacturer_part_no", p),
            None => {
                put(&mut out, "manufacturer_part_no", Value::Null);
                put(&mut out, "manufacturer", Value::Null);
            }
        }
    } else {
        put(&mut out, "manufacturer", get(item, "default_item_manufacturer"));
        put(
            &mut out,
            "manufacturer_part_no",
            get(item, "default_manufacturer_part_no"),
        );
    }

    if has_field(ctx, &format!("{doctype} Item"), "barcode") {
        let barcodes: Vec<Value> = rows(item, "barcodes").iter().map(|b| get(b, "barcode")).collect();
        if let [barcode] = barcodes.as_slice() {
            put(&mut out, "barcode", barcode.clone());
        }
    }

    let weight = float(&out, "weight_per_unit");
    if weight != 0.0 {
        put(&mut out, "total_weight", weight * stock_qty);
    }
    Ok(out)
}

fn tax_valid_from(tax: &Value) -> NaiveDate {
    date(tax, "valid_from").unwrap_or(NaiveDate::MIN)
}

/// `get_item_tax_priority`: tanggal berlaku, lalu ada tidaknya batas tarif bersih.
fn tax_priority(tax: &Value) -> (NaiveDate, bool) {
    (tax_valid_from(tax), float(tax, "maximum_net_rate") > 0.0)
}

/// `is_within_valid_range`: `base_net_rate` di antara batas tarif bersih baris (tanpa batas selalu berlaku).
fn within_valid_range(args: &Value, tax: &Value) -> bool {
    let max = float(tax, "maximum_net_rate");
    if max == 0.0 {
        return true;
    }
    let rate = float(args, "base_net_rate");
    float(tax, "minimum_net_rate") <= rate && rate <= max
}

/// `get_applicable_item_taxes`: baris Item Tax dengan template aktif milik company, sudah berlaku pada tanggal
/// transaksi, dan sesuai batas tarif.
pub fn get_applicable_item_taxes(ctx: &mut Ctx<'_>, args: &Value, taxes: &[Value]) -> Result<Vec<Value>> {
    let on = ["bill_date", "posting_date", "transaction_date"]
        .iter()
        .find(|k| truthy(args.get(**k)))
        .and_then(|k| date(args, k))
        .unwrap_or_else(|| today(ctx));
    let mut out = Vec::new();
    for tax in taxes {
        let Some(template) = record(ctx, "Item Tax Template", text(tax, "item_tax_template"))? else {
            continue;
        };
        if !flag(&template, "disabled")
            && text(&template, "company") == text(args, "company")
            && tax_valid_from(tax) <= on
            && within_valid_range(args, tax)
        {
            out.push(tax.clone());
        }
    }
    Ok(out)
}

/// `get_latest_item_taxes`: per (induk, kategori pajak) hanya baris dengan prioritas tertinggi.
pub fn get_latest_item_taxes(taxes: &[Value]) -> Vec<Value> {
    let mut sorted = taxes.to_vec();
    // stabil dan menurun, seperti `sorted(..., reverse=True)`
    sorted.sort_by_key(|t| std::cmp::Reverse(tax_priority(t)));
    let mut latest: HashMap<(String, String, String), (NaiveDate, bool)> = HashMap::new();
    sorted
        .into_iter()
        .filter(|tax| {
            let key = (
                text(tax, "parenttype").to_string(),
                text(tax, "parent").to_string(),
                text(tax, "tax_category").to_string(),
            );
            *latest.entry(key).or_insert_with(|| tax_priority(tax)) == tax_priority(tax)
        })
        .collect()
}

/// `_get_item_tax_template(ctx, taxes, out)`: template untuk kategori pajak transaksi; template yang sudah
/// terpasang dipertahankan bila masih berlaku.
pub fn item_tax_template_from(
    ctx: &mut Ctx<'_>,
    args: &Value,
    taxes: &[Value],
    out: &mut Value,
) -> Result<Option<String>> {
    let taxes = get_latest_item_taxes(&get_applicable_item_taxes(ctx, args, taxes)?);
    let category = text(args, "tax_category");
    let in_category: Vec<&str> = taxes
        .iter()
        .filter(|t| text(t, "tax_category") == category)
        .map(|t| text(t, "item_tax_template"))
        .collect();
    if let Some(current) = set(args, "item_tax_template") {
        let valid = if in_category.is_empty() {
            taxes.iter().any(|t| text(t, "item_tax_template") == current)
        } else {
            in_category.contains(&current)
        };
        if valid {
            put(out, "item_tax_template", current);
            return Ok(Some(current.to_string()));
        }
    }
    Ok(in_category.first().map(|t| {
        put(out, "item_tax_template", *t);
        (*t).to_string()
    }))
}

/// `get_item_tax_template(ctx, item, out)`: dari tabel pajak item, lalu naik ke Item Group induk.
pub fn get_item_tax_template(
    ctx: &mut Ctx<'_>,
    args: &Value,
    item: &Value,
    out: &mut Value,
) -> Result<Option<String>> {
    let taxes = rows(item, "taxes");
    if !taxes.is_empty() {
        if let Some(t) = item_tax_template_from(ctx, args, taxes, out)? {
            return Ok(Some(t));
        }
    }
    let mut group = owned(item, "item_group");
    // batas kedalaman: pohon grup yang rusak (siklus) tidak boleh membuat loop tanpa akhir
    for _ in 0..64 {
        let Some(name) = group else {
            break;
        };
        let Some(doc) = document(ctx, "Item Group", &name)? else {
            break;
        };
        if let Some(t) = item_tax_template_from(ctx, args, rows(&doc, "taxes"), out)? {
            return Ok(Some(t));
        }
        group = owned(&doc, "parent_item_group");
    }
    Ok(None)
}

/// Teks JSON seperti `json.dumps` Python (`ensure_ascii`).
pub(crate) fn py_json_str(s: &str) -> String {
    let mut out = String::from('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if c.is_ascii() && u32::from(c) >= 0x20 => out.push(c),
            c => {
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
    }
    out.push('"');
    out
}

/// Nilai JSON dokumen apa adanya, dalam format `json.dumps` Python.
fn py_json_value(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => py_json_str(s),
        other => serde_json::to_string(other).unwrap_or_else(|_| "null".into()),
    }
}

/// `_get_item_tax_map(doc, tax_template, as_json=True)`: tarif per akun pajak dari baris pajak dokumen (yang tidak
/// diisi template item), ditimpa baris template untuk akun milik company dokumen. Teks JSON persis seperti Python.
pub fn get_item_tax_map(ctx: &mut Ctx<'_>, doc: &Value, tax_template: Option<&str>) -> Result<String> {
    let mut map: Vec<(String, String)> = Vec::new();
    let mut insert = |key: String, value: String| match map.iter_mut().find(|(k, _)| *k == key) {
        Some(entry) => entry.1 = value,
        None => map.push((key, value)),
    };
    for tax in rows(doc, "taxes")
        .iter()
        .filter(|t| !flag(t, "set_by_item_tax_template"))
    {
        insert(
            text(tax, "account_head").to_string(),
            py_json_value(&get(tax, "rate")),
        );
    }
    if let Some(name) = tax_template.filter(|t| !t.is_empty()) {
        let template = document(ctx, "Item Tax Template", name)?
            .ok_or_else(|| Error::not_found("Item Tax Template", name))?;
        for row in rows(&template, "taxes") {
            let account = text(row, "tax_type");
            let account_company = record(ctx, "Account", account)?.and_then(|a| owned(&a, "company"));
            if account_company.as_deref() == set(doc, "company") {
                let rate = if flag(row, "not_applicable") {
                    py_json_str(NOT_APPLICABLE_TAX)
                } else {
                    py_repr(float(row, "tax_rate"))
                };
                insert(account.to_string(), rate);
            }
        }
    }
    let body: Vec<String> = map
        .iter()
        .map(|(k, v)| format!("{}: {v}", py_json_str(k)))
        .collect();
    Ok(format!("{{{}}}", body.join(", ")))
}

/// `get_party_item_code`: kode item customer (per customer, lalu per grup customer) atau nomor part supplier.
pub fn get_party_item_code(ctx: &mut Ctx<'_>, args: &Value, item: &Value, out: &mut Value) -> Result<()> {
    let kind = text(args, "transaction_type");
    if kind == "selling" {
        if let Some(customer) = set(args, "customer") {
            put(out, "customer_item_code", Value::Null);
            if set(args, "quotation_to").is_some_and(|q| q != "Customer") {
                return Ok(());
            }
            let items = rows(item, "customer_items");
            if let Some(row) = items.iter().find(|r| text(r, "customer_name") == customer) {
                put(out, "customer_item_code", get(row, "ref_code"));
            } else {
                let group = record(ctx, "Customer", customer)?.and_then(|c| owned(&c, "customer_group"));
                if let Some(row) = items
                    .iter()
                    .find(|r| set(r, "customer_group") == group.as_deref())
                {
                    if set(row, "customer_name").is_none() {
                        put(out, "customer_item_code", get(row, "ref_code"));
                    }
                }
            }
        }
    }
    if kind == "buying" {
        if let Some(supplier) = set(args, "supplier") {
            let part = rows(item, "supplier_items")
                .iter()
                .find(|r| text(r, "supplier") == supplier)
                .map_or(Value::Null, |r| get(r, "supplier_part_no"));
            put(out, "supplier_part_no", part);
        }
    }
    Ok(())
}

/// `get_tax_withholding_category`: dari item, selain itu dari supplier/customer.
pub fn get_tax_withholding_category(
    ctx: &mut Ctx<'_>,
    args: &Value,
    item: &Value,
    out: &mut Value,
) -> Result<()> {
    let selling = text(args, "transaction_type") == "selling";
    let field = if selling {
        "sales_tax_withholding_category"
    } else {
        "purchase_tax_withholding_category"
    };
    let category = if let Some(c) = owned(item, field) {
        Some(c)
    } else if !selling && set(args, "supplier").is_some() {
        record(ctx, "Supplier", text(args, "supplier"))?.and_then(|s| owned(&s, "tax_withholding_category"))
    } else if selling && set(args, "customer").is_some() {
        record(ctx, "Customer", text(args, "customer"))?.and_then(|c| owned(&c, "tax_withholding_category"))
    } else {
        None
    };
    put(
        out,
        "tax_withholding_category",
        category.map_or(Value::Null, Value::from),
    );
    Ok(())
}

/// Saringan `get_item_price`.
#[derive(Debug, Clone, Default)]
pub struct PriceQuery {
    /// Price List.
    pub price_list: Option<String>,
    /// Satuan harga (`""` di Item Price berlaku untuk semua satuan).
    pub uom: Option<String>,
    /// Customer.
    pub customer: Option<String>,
    /// Supplier.
    pub supplier: Option<String>,
    /// Tanggal transaksi.
    pub transaction_date: Option<NaiveDate>,
    /// Batch.
    pub batch_no: Option<String>,
}

impl PriceQuery {
    fn from_args(args: &Value) -> PriceQuery {
        PriceQuery {
            price_list: owned(args, "price_list"),
            uom: owned(args, "uom"),
            customer: owned(args, "customer"),
            supplier: owned(args, "supplier"),
            transaction_date: date(args, "transaction_date"),
            batch_no: owned(args, "batch_no"),
        }
    }
}

fn min_date() -> NaiveDate {
    NaiveDate::from_ymd_opt(2000, 1, 1).unwrap_or(NaiveDate::MIN)
}

fn max_date() -> NaiveDate {
    NaiveDate::from_ymd_opt(2500, 12, 31).unwrap_or(NaiveDate::MAX)
}

/// `get_item_price(pctx, item_code, ignore_party, force_batch_no, limit)`: baris Item Price yang cocok, urut
/// harga pihak lebih dulu, batch, `valid_from` terbaru, satuan, lalu nama (menurun).
pub fn get_item_price(
    ctx: &mut Ctx<'_>,
    q: &PriceQuery,
    item_code: &str,
    ignore_party: bool,
    force_batch_no: bool,
    limit: Option<usize>,
) -> Result<Vec<Value>> {
    let Some(price_list) = q.price_list.as_deref() else {
        return Ok(Vec::new());
    };
    if !ctx.registry.has("Item Price") {
        return Ok(Vec::new());
    }
    let filters = [
        ("item_code", Value::from(item_code)),
        ("price_list", Value::from(price_list)),
    ];
    let party = if ignore_party {
        None
    } else if q.customer.is_some() {
        Some(("customer", q.customer.as_deref()))
    } else if q.supplier.is_some() {
        Some(("supplier", q.supplier.as_deref()))
    } else {
        Some(("", None))
    };
    let mut prices: Vec<Value> = ctx
        .store
        .find("Item Price", &filters)?
        .into_iter()
        .map(Value::Object)
        .filter(|p| {
            let uom = text(p, "uom");
            let batch = text(p, "batch_no");
            let uom_ok = uom.is_empty() || Some(uom) == q.uom.as_deref();
            let batch_ok = if force_batch_no {
                q.batch_no.as_deref().is_some_and(|b| b == batch)
            } else {
                batch.is_empty() || Some(batch) == q.batch_no.as_deref()
            };
            let without_party = text(p, "customer").is_empty() && text(p, "supplier").is_empty();
            let party_ok = match party {
                None => true,
                Some((field, Some(value))) => text(p, field) == value || without_party,
                Some(_) => without_party,
            };
            let date_ok = q.transaction_date.is_none_or(|d| {
                date(p, "valid_from").unwrap_or_else(min_date) <= d
                    && date(p, "valid_upto").unwrap_or_else(max_date) >= d
            });
            uom_ok && batch_ok && party_ok && date_ok
        })
        .collect();
    let party_field = match party {
        Some((field, Some(_))) => field,
        _ => "",
    };
    prices.sort_by(|a, b| {
        let desc = |k: &str| text(b, k).cmp(text(a, k));
        let party_order = if party_field.is_empty() {
            Ordering::Equal
        } else {
            desc(party_field)
        };
        party_order
            .then_with(|| desc("batch_no"))
            .then_with(|| {
                date(a, "valid_from")
                    .is_none()
                    .cmp(&date(b, "valid_from").is_none())
            })
            .then_with(|| date(b, "valid_from").cmp(&date(a, "valid_from")))
            .then_with(|| desc("uom"))
            .then_with(|| desc("name"))
    });
    if let Some(limit) = limit {
        prices.truncate(limit);
    }
    Ok(prices)
}

/// `get_prices_fitting_packing_unit`: harga pertama yang tanpa packing unit atau qty-nya kelipatan packing unit.
pub fn get_prices_fitting_packing_unit(prices: Vec<Value>, desired_qty: f64) -> Vec<Value> {
    prices
        .into_iter()
        .find(|p| {
            let unit = float(p, "packing_unit");
            unit == 0.0 || (desired_qty != 0.0 && desired_qty % unit == 0.0)
        })
        .into_iter()
        .collect()
}

fn is_party_price(prices: &[Value]) -> bool {
    prices
        .first()
        .is_some_and(|p| set(p, "customer").is_some() || set(p, "supplier").is_some())
}

/// `ctx.get("conversion_factor", 1)`: 1 hanya bila kunci tidak ada.
fn conversion_factor_or_one(args: &Value) -> f64 {
    args.get("conversion_factor").map_or(1.0, to_float)
}

/// `get_stock_qty_precision`: presisi `stock_qty` baris transaksi, atau `packing_unit` Item Price.
fn stock_qty_precision(ctx: &Ctx<'_>, args: &Value) -> u32 {
    let mut doctype = text(args, "doctype").to_string();
    if !doctype.is_empty() && !(ctx.registry.has(&doctype) && ctx.doctype(&doctype).is_ok_and(|m| m.istable))
    {
        doctype = format!("{doctype} Item");
    }
    if has_field(ctx, &doctype, "stock_qty") {
        float_precision(ctx, &doctype, "stock_qty")
    } else {
        float_precision(ctx, "Item Price", "packing_unit")
    }
}

/// `get_party_price_in_stock_uom`: harga khusus pihak dalam satuan stok mengalahkan harga umum satuan baris.
fn party_price_in_stock_uom(
    ctx: &mut Ctx<'_>,
    args: &Value,
    q: &PriceQuery,
    item_code: &str,
) -> Result<Option<Vec<Value>>> {
    if (q.customer.is_none() && q.supplier.is_none()) || text(args, "uom") == text(args, "stock_uom") {
        return Ok(None);
    }
    let mut stock_q = q.clone();
    stock_q.uom = owned(args, "stock_uom");
    let prices = get_item_price(ctx, &stock_q, item_code, false, false, None)?;
    let precision = stock_qty_precision(ctx, args);
    let stock_qty = round(
        ctx,
        float(args, "qty") * conversion_factor_or_one(args),
        precision,
    );
    let prices = get_prices_fitting_packing_unit(prices, stock_qty);
    Ok(is_party_price(&prices).then_some(prices))
}

/// `get_price_list_rate_for(ctx, item_code)`: harga Price List item dalam satuan baris; `None` bila tidak ada.
pub fn get_price_list_rate_for(ctx: &mut Ctx<'_>, args: &Value, item_code: &str) -> Result<Option<f64>> {
    let mut q = PriceQuery::from_args(args);
    let prices = get_item_price(ctx, &q, item_code, false, false, None)?;
    let ignore_party = flag(args, "ignore_party");
    let mut data = Vec::new();
    if !prices.is_empty() {
        if truthy(args.get("qty")) {
            data = get_prices_fitting_packing_unit(prices, float(args, "qty"));
            if !is_party_price(&data) {
                if let Some(party) = party_price_in_stock_uom(ctx, args, &q, item_code)? {
                    data = party;
                }
            }
        }
    } else {
        let mut general = if ignore_party {
            get_item_price(ctx, &q, item_code, true, false, Some(1))?
        } else {
            Vec::new()
        };
        if general.is_empty() && text(args, "uom") != text(args, "stock_uom") {
            q.uom = owned(args, "stock_uom");
            general = get_item_price(ctx, &q, item_code, ignore_party, false, Some(1))?;
        }
        data = general;
    }
    let Some(price) = data.first() else {
        return Ok(None);
    };
    let rate = float(price, "price_list_rate");
    if text(price, "uom") == text(args, "uom") || truthy(args.get("price_list_uom_dependant")) {
        Ok(Some(rate))
    } else {
        Ok(Some(rate * conversion_factor_or_one(args)))
    }
}

/// `get_price_list_currency_and_exchange_rate`: mata uang Price List dan kursnya ke mata uang company.
pub fn get_price_list_currency_and_exchange_rate(ctx: &mut Ctx<'_>, args: &mut Value) -> Result<Value> {
    let Some(price_list) = owned(args, "price_list") else {
        return Ok(empty());
    };
    let doctype = text(args, "doctype").to_string();
    if SALES_DOCTYPES.contains(&doctype.as_str()) {
        put(args, "exchange_rate", "for_selling");
    } else if PURCHASE_DOCTYPES.contains(&doctype.as_str()) {
        put(args, "exchange_rate", "for_buying");
    }
    let details = record(ctx, "Price List", &price_list)?.filter(|p| flag(p, "enabled"));
    let Some(details) = details else {
        return throw(format!("Price List {price_list} is disabled or does not exist"));
    };
    let list_currency = text(&details, "currency").to_string();
    let mut plc = float(args, "plc_conversion_rate");
    let company_currency = company_currency(ctx, text(args, "company"))?;
    let changed =
        !list_currency.is_empty() && set(args, "price_list_currency").is_some_and(|c| c != list_currency);
    if plc == 0.0 || changed {
        let on = date(args, "transaction_date").unwrap_or_else(|| today(ctx));
        let side = Side::from_args(text(args, "exchange_rate"));
        let rate = get_exchange_rate(ctx, &list_currency, &company_currency, on, side)?;
        if rate != 0.0 {
            plc = rate;
        }
    }
    if plc == 0.0 && list_currency == text(args, "currency") {
        plc = float(args, "conversion_rate");
    }
    let mut out = Map::new();
    out.insert("price_list_currency".into(), Value::from(list_currency));
    out.insert(
        "price_list_uom_dependant".into(),
        get(&details, "price_not_uom_dependent"),
    );
    out.insert("plc_conversion_rate".into(), Value::from(plc));
    Ok(Value::Object(out))
}

fn mandatory_rate(label: &str, currency: &str, company_currency: &str) -> Error {
    Error::validation(format!(
        "{label} is mandatory. Maybe Currency Exchange record is not created for {currency} to {company_currency}."
    ))
}

/// `validate_conversion_rate(ctx, meta)` di `get_item_details.py`: kurs dokumen diisi dan dibulatkan.
fn validate_conversion_rate(ctx: &mut Ctx<'_>, args: &mut Value, doctype: &str) -> Result<()> {
    let company_currency = company_currency(ctx, text(args, "company"))?;
    let currency = text(args, "currency").to_string();
    if float(args, "conversion_rate") == 0.0 && currency == company_currency {
        put(args, "conversion_rate", 1.0);
    }
    if !flag(args, "ignore_conversion_rate")
        && float(args, "conversion_rate") == 1.0
        && currency != company_currency
    {
        let side = if SALES_DOCTYPES.contains(&doctype) {
            Side::Selling
        } else {
            Side::Buying
        };
        let on = date(args, "transaction_date").unwrap_or_else(|| today(ctx));
        let rate = get_exchange_rate(ctx, &currency, &company_currency, on, side)?;
        put(args, "conversion_rate", if rate != 0.0 { rate } else { 1.0 });
    }
    let rate = float(args, "conversion_rate");
    if rate == 0.0 {
        return Err(mandatory_rate(
            &label(ctx, doctype, "conversion_rate"),
            &currency,
            &company_currency,
        ));
    }
    let precision = float_precision(ctx, doctype, "conversion_rate");
    put(args, "conversion_rate", round(ctx, rate, precision));
    Ok(())
}

/// `validate_price_list_conversion_rate`.
fn validate_price_list_conversion_rate(ctx: &mut Ctx<'_>, args: &mut Value, doctype: &str) -> Result<()> {
    let Some(list_currency) = owned(args, "price_list_currency") else {
        return throw("Price List Currency not selected");
    };
    let rate = float(args, "plc_conversion_rate");
    if rate == 0.0 {
        let company_currency = company_currency(ctx, text(args, "company"))?;
        return Err(mandatory_rate(
            &label(ctx, doctype, "plc_conversion_rate"),
            &list_currency,
            &company_currency,
        ));
    }
    if has_field(ctx, doctype, "plc_conversion_rate") {
        let precision = float_precision(ctx, doctype, "plc_conversion_rate");
        put(args, "plc_conversion_rate", round(ctx, rate, precision));
    }
    Ok(())
}

/// `get_price_list_rate(ctx, item_doc)`: `price_list_rate` baris dalam mata uang dokumen.
pub fn get_price_list_rate(ctx: &mut Ctx<'_>, args: &mut Value, item: &Value) -> Result<Value> {
    let mut out = empty();
    let doctype = owned(args, "parenttype")
        .or_else(|| owned(args, "doctype"))
        .unwrap_or_default();
    let has_currency = has_field(ctx, &doctype, "currency");
    if !has_currency && !truthy(args.get("currency")) {
        return Ok(out);
    }
    if set(args, "price_list_currency").is_none() || float(args, "plc_conversion_rate") == 0.0 {
        let details = get_price_list_currency_and_exchange_rate(ctx, args)?;
        merge(args, details);
    }
    if has_currency {
        validate_conversion_rate(ctx, args, &doctype)?;
    }
    if args.get("price_list_uom_dependant").is_none_or(Value::is_null) {
        if let Some(price_list) = owned(args, "price_list") {
            let dependant = record(ctx, "Price List", &price_list)?
                .map_or(Value::Null, |p| get(&p, "price_not_uom_dependent"));
            put(args, "price_list_uom_dependant", dependant);
        }
    }
    let mut rate = get_price_list_rate_for(ctx, args, text(item, "name"))?;
    if rate.is_none() {
        if let Some(template) = set(item, "variant_of") {
            rate = get_price_list_rate_for(ctx, args, template)?;
        }
    }
    let Some(rate) = rate else {
        return Ok(out);
    };
    if has_currency {
        validate_price_list_conversion_rate(ctx, args, &doctype)?;
    }
    let conversion_rate = float(args, "conversion_rate");
    if conversion_rate == 0.0 {
        return throw("float division by zero");
    }
    put(
        &mut out,
        "price_list_rate",
        rate * float(args, "plc_conversion_rate") / conversion_rate,
    );
    Ok(out)
}

/// `_get_bin_details(item_code, warehouse, company, include_child_warehouses)`: jumlah qty Bin gudang (dan
/// turunannya), serta total stok company.
pub fn get_bin_details(
    ctx: &mut Ctx<'_>,
    item_code: &str,
    warehouse: Option<&str>,
    company: Option<&str>,
    include_child_warehouses: bool,
) -> Result<Value> {
    let mut out = Map::new();
    let (mut projected, mut actual, mut reserved) = (0.0, 0.0, 0.0);
    let has_bin = ctx.registry.has("Bin");
    if let Some(warehouse) = warehouse.filter(|w| !w.is_empty()) {
        let mut warehouses = vec![warehouse.to_string()];
        if include_child_warehouses
            && ctx.registry.has("Warehouse")
            && record(ctx, "Warehouse", warehouse)?.is_some()
        {
            warehouses.extend(nestedset::descendants_of(ctx, "Warehouse", warehouse)?);
        }
        if has_bin {
            for bin in ctx.store.find("Bin", &[("item_code", Value::from(item_code))])? {
                let bin = Value::Object(bin);
                if warehouses.iter().any(|w| w == text(&bin, "warehouse")) {
                    projected += float(&bin, "projected_qty");
                    actual += float(&bin, "actual_qty");
                    reserved += float(&bin, "reserved_qty");
                }
            }
        }
    }
    out.insert("projected_qty".into(), Value::from(projected));
    out.insert("actual_qty".into(), Value::from(actual));
    out.insert("reserved_qty".into(), Value::from(reserved));
    if let Some(company) = company.filter(|c| !c.is_empty()) {
        let mut total: Option<f64> = None;
        if has_bin {
            for bin in ctx.store.find("Bin", &[("item_code", Value::from(item_code))])? {
                let bin = Value::Object(bin);
                let wh_company =
                    record(ctx, "Warehouse", text(&bin, "warehouse"))?.and_then(|w| owned(&w, "company"));
                if wh_company.as_deref() == Some(company) {
                    *total.get_or_insert(0.0) += float(&bin, "actual_qty");
                }
            }
        }
        out.insert(
            "company_total_stock".into(),
            total.map_or(Value::Null, Value::from),
        );
    }
    Ok(Value::Object(out))
}

/// `update_bin_details`.
fn update_bin_details(ctx: &mut Ctx<'_>, args: &Value, out: &mut Value) -> Result<()> {
    let item_code = text(args, "item_code").to_string();
    if text(args, "doctype") == "Material Request"
        && text(args, "material_request_type") == "Material Transfer"
    {
        let from = owned(args, "from_warehouse");
        let permitted = is_within_warehouse_permissions(ctx, from.as_deref())?;
        let details = get_bin_details(
            ctx,
            &item_code,
            from.as_deref().filter(|_| permitted),
            None,
            false,
        )?;
        merge(out, details);
    } else if let Some(warehouse) = owned(out, "warehouse") {
        let needs_total = match set(args, "child_doctype") {
            None => true,
            Some(child) => has_field(ctx, child, "company_total_stock"),
        };
        let company = owned(args, "company").filter(|_| needs_total);
        let details = get_bin_details(ctx, &item_code, Some(&warehouse), company.as_deref(), true)?;
        merge(out, details);
    }
    Ok(())
}

/// `get_default_warehouse(item_code, company)`.
fn default_warehouse(ctx: &mut Ctx<'_>, item: &Value, company: &str) -> Result<Option<String>> {
    Ok(Defaults::load(ctx, item, company)?.first("default_warehouse"))
}

/// `_get_valuation_rate(item_code, company, warehouse)`: valuasi Bin untuk item stok, rata-rata faktur pembelian
/// untuk item non-stok; 0 untuk gudang grup.
pub fn get_valuation_rate(
    ctx: &mut Ctx<'_>,
    item_code: &str,
    company: &str,
    warehouse: Option<&str>,
) -> Result<f64> {
    if let Some(w) = warehouse {
        if record(ctx, "Warehouse", w)?.is_some_and(|r| flag(&r, "is_group")) {
            return Ok(0.0);
        }
    }
    let item = load_item(ctx, item_code)?;
    let defaults = get_item_defaults(&item, company);
    if flag(&defaults, "is_stock_item") {
        let warehouse = match warehouse {
            Some(w) => Some(w.to_string()),
            None => {
                let default = default_warehouse(ctx, &item, company)?;
                get_accessible_warehouse(ctx, &[default])?
            }
        };
        let bin = match (&warehouse, ctx.registry.has("Bin")) {
            (Some(w), true) => ctx
                .store
                .find(
                    "Bin",
                    &[
                        ("item_code", Value::from(item_code)),
                        ("warehouse", Value::from(w.as_str())),
                    ],
                )?
                .into_iter()
                .next(),
            _ => None,
        };
        return Ok(match bin {
            Some(bin) => bin.get("valuation_rate").map_or(0.0, to_float),
            None => float(&defaults, "valuation_rate"),
        });
    }
    if !ctx.registry.has("Purchase Invoice Item") {
        return Ok(0.0);
    }
    let filters = [
        ("item_code", Value::from(item_code)),
        ("docstatus", Value::from(1)),
    ];
    let (mut amount, mut qty) = (0.0, 0.0);
    for row in ctx.store.find("Purchase Invoice Item", &filters)? {
        let row = Value::Object(row);
        amount += float(&row, "base_net_amount");
        qty += float(&row, "qty") * float(&row, "conversion_factor");
    }
    Ok(if qty == 0.0 { 0.0 } else { amount / qty })
}

/// `get_default_bom(item_code)`: BOM aktif default item, atau templatnya.
fn get_default_bom(ctx: &mut Ctx<'_>, item: &Value) -> Result<Option<String>> {
    if !ctx.registry.has("BOM") {
        return Ok(None);
    }
    let mut candidates = vec![text(item, "name").to_string()];
    candidates.extend(owned(item, "variant_of"));
    for code in candidates {
        let filters = [
            ("item", Value::from(code.as_str())),
            ("is_active", Value::from(1)),
            ("is_default", Value::from(1)),
            ("docstatus", Value::from(1)),
        ];
        if let Some(bom) = ctx.store.find("BOM", &filters)?.first() {
            return Ok(bom.get("name").and_then(Value::as_str).map(str::to_string));
        }
    }
    Ok(None)
}

/// `get_active_product_bundle(item_code)`.
fn get_active_product_bundle(ctx: &mut Ctx<'_>, item_code: &str) -> Result<Option<String>> {
    if item_code.is_empty() || !has_field(ctx, "Product Bundle", "new_item_code") {
        return Ok(None);
    }
    let mut filters = vec![
        ("new_item_code", Value::from(item_code)),
        ("docstatus", Value::from(1)),
        ("disabled", Value::from(0)),
    ];
    if has_field(ctx, "Product Bundle", "is_active") {
        filters.push(("is_active", Value::from(1)));
    }
    Ok(ctx
        .store
        .find("Product Bundle", &filters)?
        .first()
        .and_then(|b| b.get("name"))
        .and_then(Value::as_str)
        .map(str::to_string))
}

/// Lengkapi argumen dengan hasil yang sudah ada, lalu gabungkan hasil `get_pricing_rule_for_item`.
fn apply_pricing_rules(
    ctx: &mut Ctx<'_>,
    args: &mut Value,
    out: &mut Value,
    doc: Option<&Value>,
    for_validate: bool,
) -> Result<()> {
    for (key, value) in out.as_object().into_iter().flatten() {
        if args.get(key).is_none_or(Value::is_null) {
            put(args, key, value.clone());
        }
    }
    if float(args, "price_list_rate") == 0.0 {
        put(args, "price_list_rate", get(out, "price_list_rate"));
    }
    let options = PricingOptions {
        for_validate,
        ..PricingOptions::default()
    };
    let (details, messages) = get_pricing_rule_for_item(ctx, args, doc, options)?;
    merge(out, details);
    if !messages.is_empty() {
        put(out, "pricing_rule_messages", messages);
    }
    Ok(())
}

/// `get_item_details(ctx, doc)`: nilai baris item untuk `args` (`item_code`, `company`, `doctype`,
/// `customer`/`supplier`, `price_list`, `currency`, `conversion_rate`, `qty`, `uom`, ...), termasuk Pricing Rule.
/// `doc` adalah dokumen induk bila ada.
pub fn get_item_details(
    ctx: &mut Ctx<'_>,
    args: &Value,
    doc: Option<&Value>,
    overwrite_warehouse: bool,
) -> Result<Value> {
    get_item_details_for(ctx, args, doc, false, overwrite_warehouse)
}

/// [`get_item_details`] dengan `for_validate`: Pricing Rule tidak mengubah harga yang sudah diisi pengguna.
pub fn get_item_details_for(
    ctx: &mut Ctx<'_>,
    args: &Value,
    doc: Option<&Value>,
    for_validate: bool,
    overwrite_warehouse: bool,
) -> Result<Value> {
    let mut a = if args.is_object() { args.clone() } else { empty() };
    if set(&a, "price_list").is_none() {
        let price_list = either(get(&a, "selling_price_list"), get(&a, "buying_price_list"));
        put(&mut a, "price_list", price_list);
    }
    set_transaction_type(&mut a);
    let item_code = text(&a, "item_code").to_string();
    let item = load_item(ctx, &item_code)?;
    validate_item_details(ctx, &a, &item)?;

    let doc = doc.filter(|d| truthy(Some(*d)));
    if let Some(d) = doc {
        put(
            &mut a,
            "transaction_date",
            either(get(d, "transaction_date"), get(d, "posting_date")),
        );
        if text(d, "doctype") == "Purchase Invoice" {
            put(&mut a, "bill_date", get(d, "bill_date"));
        }
    }
    let doctype = text(&a, "doctype").to_string();
    let company = text(&a, "company").to_string();

    let mut out = get_basic_details(ctx, &mut a, &item, overwrite_warehouse)?;
    get_item_tax_template(ctx, &a, &item, &mut out)?;
    let template = owned(&out, "item_tax_template").or_else(|| owned(&a, "item_tax_template"));
    let tax_map = get_item_tax_map(ctx, doc.unwrap_or(&a), template.as_deref())?;
    put(&mut out, "item_tax_rate", tax_map);
    get_party_item_code(ctx, &a, &item, &mut out)?;
    if matches!(doctype.as_str(), "Sales Invoice" | "Purchase Invoice") {
        get_tax_withholding_category(ctx, &a, &item, &mut out)?;
    }
    if matches!(doctype.as_str(), "Sales Order" | "Quotation") {
        let warehouse = owned(&out, "warehouse");
        let rate = get_valuation_rate(ctx, &item_code, &company, warehouse.as_deref())?;
        put(&mut out, "valuation_rate", rate);
    }

    // harga customer tidak pernah dicari untuk dokumen pembelian
    let current_customer = get(&a, "customer");
    if matches!(
        doctype.as_str(),
        "Purchase Order" | "Purchase Receipt" | "Purchase Invoice"
    ) {
        put(&mut a, "customer", Value::Null);
    }
    let prices = get_price_list_rate(ctx, &mut a, &item)?;
    merge(&mut out, prices);
    if float(&out, "price_list_rate") == 0.0
        && text(&a, "transaction_type") == "selling"
        && setting_flag(ctx, "Selling Settings", "fallback_to_default_price_list")?
    {
        let mut fallback = a.clone();
        put(
            &mut fallback,
            "price_list",
            setting(ctx, "Selling Settings", "selling_price_list")?,
        );
        put(&mut fallback, "price_list_uom_dependant", Value::Null);
        let prices = get_price_list_rate(ctx, &mut fallback, &item)?;
        merge(&mut out, prices);
    }
    put(&mut a, "customer", current_customer);

    if flag(&item, "is_stock_item") {
        update_bin_details(ctx, &a, &mut out)?;
    }
    apply_pricing_rules(ctx, &mut a, &mut out, doc, for_validate)?;

    if let Some(on) = date(&a, "transaction_date") {
        let lead_time = int(&item, "lead_time_days");
        if lead_time != 0 {
            let schedule = iso(add_days(on, lead_time));
            put(&mut out, "schedule_date", schedule.as_str());
            put(&mut out, "lead_time_date", schedule);
        }
    }
    if flag(&a, "is_subcontracted") {
        let bom = match owned(&a, "bom") {
            Some(b) => Some(b),
            None => get_default_bom(ctx, &item)?,
        };
        put(&mut out, "bom", bom.map_or(Value::Null, Value::from));
    }
    let bundle = get_active_product_bundle(ctx, &item_code)?;
    put(&mut out, "is_product_bundle", i64::from(bundle.is_some()));
    match bundle {
        None => put(&mut out, "product_bundle", Value::Null),
        Some(b) if set(&a, "product_bundle").is_none() => put(&mut out, "product_bundle", b),
        Some(_) => {}
    }
    if doctype == "Material Request" {
        let rate = match float(&a, "rate") {
            r if r != 0.0 => r,
            _ => float(&out, "price_list_rate"),
        };
        put(&mut out, "rate", rate);
        put(&mut out, "amount", float(&a, "qty") * rate);
    }
    if let Some(map) = out.as_object_mut() {
        for field in STANDARD_FIELDS {
            map.remove(field);
        }
    }
    Ok(out)
}
