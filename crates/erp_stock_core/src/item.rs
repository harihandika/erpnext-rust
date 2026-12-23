//! Master Item (STK-02-005). Port `stock/doctype/item/item.py` dan bagian `controllers/item_variant.py` yang dipakai
//! validasi Item.
//!
//! Belum: stok awal (`opening_stock` membuat Stock Reconciliation, ada di crate `erp_stock`), Item Price otomatis dari
//! `standard_rate` dengan kurs, salin perubahan template ke varian (`update_variants`), kode varian otomatis
//! (`make_variant_item_code`), varian berdasarkan Manufacturer, pembersihan HTML deskripsi, cek checksum barcode
//! (`barcodenumber`), rename/merge Item, dan pesan `msgprint` (hanya informasi).

use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::rust_decimal::prelude::{FromPrimitive, ToPrimitive};
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::num::{cint, flt};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result, defaults, naming, nestedset, single};

use crate::item_series::{SERIES_FIELDS, problems_message, series_problems};
use crate::{
    Item, ItemPrice, ItemVariantAttribute, StockLedgerEntry, StockSettings, UomConversionDetail, Warehouse,
};

fn s(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("")
}

fn set(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn flag(row: &Row, key: &str) -> bool {
    row.get(key).is_some_and(|v| cint(v, 0) != 0)
}

fn bold(text: &str) -> String {
    format!("<strong>{text}</strong>")
}

fn stock_setting(ctx: &mut Ctx<'_>, field: &str) -> Result<Value> {
    single::get_value(ctx, StockSettings::DOCTYPE, field)
}

fn stock_setting_on(ctx: &mut Ctx<'_>, field: &str) -> Result<bool> {
    Ok(cint(&stock_setting(ctx, field)?, 0) != 0)
}

fn item_row(ctx: &mut Ctx<'_>, item_code: &str) -> Result<Option<Row>> {
    store::get(ctx.store, Item::DOCTYPE, item_code)
}

fn find(ctx: &mut Ctx<'_>, doctype: &str, filters: &[(&str, Value)]) -> Result<Vec<Row>> {
    if !ctx.registry.has(doctype) {
        return Ok(Vec::new());
    }
    ctx.store.find(doctype, filters)
}

/// Baris anak milik Item `parent` di tabel `doctype`.
fn child_rows(ctx: &mut Ctx<'_>, doctype: &str, parent: &str) -> Result<Vec<Row>> {
    find(
        ctx,
        doctype,
        &[
            ("parenttype", Value::from(Item::DOCTYPE)),
            ("parent", Value::from(parent)),
        ],
    )
}

/// `get_uom_conv_factor`: faktor `uom` terhadap `stock_uom` dari `UOM Conversion Factor` (langsung, kebalikan, atau
/// lewat satuan perantara dalam kategori yang sama). `None` bila tidak ada.
pub fn uom_conversion_factor(ctx: &mut Ctx<'_>, uom: &str, stock_uom: &str) -> Result<Option<Decimal>> {
    if uom == stock_uom {
        return Ok(Some(Decimal::ONE));
    }
    const DOCTYPE: &str = "UOM Conversion Factor";
    let mut rows = find(ctx, DOCTYPE, &[])?;
    rows.retain(|r| flt(r.get("value").unwrap_or(&Value::Null)) > Decimal::ZERO);
    rows.sort_by(|a, b| text(a, "name").cmp(text(b, "name")));
    let value = |r: &Row| {
        flt(r.get("value").unwrap_or(&Value::Null))
            .to_f64()
            .unwrap_or(0.0)
    };
    let rounding = ctx.numbers.rounding;
    // presisi field `value` (Float tanpa presisi: 9 di Frappe)
    let rounded = |v: f64| Decimal::from_f64(frappe_core::float::rounded(v, 9, rounding));
    if let Some(r) = rows
        .iter()
        .find(|r| text(r, "to_uom") == stock_uom && text(r, "from_uom") == uom)
    {
        return Ok(Some(flt(r.get("value").unwrap_or(&Value::Null))));
    }
    if let Some(r) = rows
        .iter()
        .find(|r| text(r, "to_uom") == uom && text(r, "from_uom") == stock_uom)
    {
        return Ok(rounded(1.0 / value(r)));
    }
    // `_get_conv_factor_via_shared_uom`
    let via = |shared: &str, other: &str, first: &str, second: &str| {
        rows.iter()
            .filter(|a| text(a, other) == first)
            .flat_map(|a| {
                rows.iter()
                    .filter(move |b| {
                        text(b, other) == second
                            && text(a, shared) == text(b, shared)
                            && text(a, "category") == text(b, "category")
                    })
                    .map(move |b| value(a) / value(b))
            })
            .next()
    };
    let found =
        via("from_uom", "to_uom", stock_uom, uom).or_else(|| via("to_uom", "from_uom", uom, stock_uom));
    Ok(found.and_then(rounded))
}

/// `get_conversion_factor(item_code, uom)`: faktor dari tabel UOM Item (template untuk varian), lalu dari `UOM
/// Conversion Factor`.
pub fn item_conversion_factor(ctx: &mut Ctx<'_>, item_code: &str, uom: &str) -> Result<Option<Decimal>> {
    let Some(item) = item_row(ctx, item_code)? else {
        return Ok(None);
    };
    let mut owners = vec![item_code.to_string()];
    if !text(&item, "variant_of").is_empty() {
        owners.push(text(&item, "variant_of").to_string());
    }
    for owner in owners {
        let rows = child_rows(ctx, UomConversionDetail::DOCTYPE, &owner)?;
        if let Some(row) = rows.iter().find(|r| text(r, "uom") == uom) {
            return Ok(Some(flt(row.get("conversion_factor").unwrap_or(&Value::Null))));
        }
    }
    uom_conversion_factor(ctx, uom, text(&item, "stock_uom"))
}

/// `check_stock_uom_with_bin`: satuan stok boleh diganti hanya bila belum ada transaksi dengan satuan lain.
fn check_stock_uom_with_bin(ctx: &mut Ctx<'_>, item_code: &str, stock_uom: &str) -> Result<()> {
    let current = item_row(ctx, item_code)?.map(|r| text(&r, "stock_uom").to_string());
    if current.as_deref() == Some(stock_uom) {
        return Ok(());
    }
    let filters = [
        ("item_code", Value::from(item_code)),
        ("is_cancelled", Value::from(0)),
    ];
    let used = ctx.store.find(StockLedgerEntry::DOCTYPE, &filters)?;
    if let Some(entry) = used.first() {
        if text(entry, "stock_uom") != stock_uom {
            return throw(format!(
                "Default Unit of Measure for Item {item_code} cannot be changed directly because you have already made some transaction(s) with another UOM. You will need to create a new Item to use a different Default UOM."
            ));
        }
    }
    const RESERVED: [&str; 8] = [
        "reserved_qty",
        "ordered_qty",
        "indented_qty",
        "planned_qty",
        "reserved_qty_for_production",
        "reserved_qty_for_sub_contract",
        "reserved_qty_for_production_plan",
        "reserved_stock",
    ];
    let bins = ctx
        .store
        .find(crate::Bin::DOCTYPE, &[("item_code", Value::from(item_code))])?;
    let busy = bins.iter().any(|b| {
        text(b, "stock_uom") != stock_uom
            && RESERVED
                .iter()
                .any(|k| b.get(*k).is_some_and(|v| flt(v) > Decimal::ZERO))
    });
    if busy {
        return throw(format!(
            "Default Unit of Measure for Item {item_code} cannot be changed directly because you have already made some transaction(s) with another UOM. You need to either cancel the linked documents or create a new Item."
        ));
    }
    for bin in bins {
        store::set_value(
            ctx.store,
            crate::Bin::DOCTYPE,
            text(&bin, "name"),
            &[("stock_uom", Value::from(stock_uom))],
        )?;
    }
    Ok(())
}

/// Varian `template` lain (selain `except`) dengan atribut persis `args` (`find_variant`).
pub fn find_variant(
    ctx: &mut Ctx<'_>,
    template: &str,
    args: &[(String, String)],
    except: &str,
) -> Result<Option<String>> {
    let variants = ctx
        .store
        .find(Item::DOCTYPE, &[("variant_of", Value::from(template))])?;
    for variant in variants {
        let name = text(&variant, "name").to_string();
        if name == except {
            continue;
        }
        let rows = child_rows(ctx, ItemVariantAttribute::DOCTYPE, &name)?;
        if rows.len() != args.len() {
            continue;
        }
        let matched = args.iter().all(|(attribute, value)| {
            rows.iter()
                .any(|r| text(r, "attribute") == attribute && text(r, "attribute_value") == value)
        });
        if matched {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

/// Banyaknya angka desimal teks angka (`len(cstr(v).split(".")[-1].rstrip("0"))`).
fn decimals(text: &str) -> usize {
    match text.rsplit_once('.') {
        Some((_, tail)) => tail.trim_end_matches('0').len(),
        None => text.trim_end_matches('0').len(),
    }
}

/// `validate_is_incremental`.
fn validate_is_incremental(row: &Row, attribute: &str, value: &str, item: &str) -> Result<()> {
    let number = |key: &str| flt(row.get(key).unwrap_or(&Value::Null)).to_f64().unwrap_or(0.0);
    let (from, to, increment) = (number("from_range"), number("to_range"), number("increment"));
    let Ok(parsed) = value.replace(',', "").trim().parse::<f64>() else {
        return Err(Error::validation_kind(
            "InvalidItemAttributeValueError",
            format!(
                "Value {} for Attribute {attribute} must be a number for Item {item}",
                bold(value)
            ),
        ));
    };
    if increment == 0.0 {
        return throw(format!("Increment for Attribute {attribute} cannot be 0"));
    }
    // `cstr(float)` Python selalu memuat titik
    let mut increment_text = flt(row.get("increment").unwrap_or(&Value::Null))
        .normalize()
        .to_string();
    if !increment_text.contains('.') {
        increment_text.push_str(".0");
    }
    let precision = decimals(value).max(decimals(&increment_text));
    let remainder = frappe_core::float::rounded(
        (parsed - from).rem_euclid(increment),
        u32::try_from(precision).unwrap_or(9),
        frappe_core::num::Rounding::default(),
    );
    let in_range = from <= parsed && parsed <= to;
    if !(in_range && (remainder == 0.0 || remainder == increment)) {
        let show = |key: &str| crate::putaway::py_float(number(key));
        return Err(Error::validation_kind(
            "InvalidItemAttributeValueError",
            format!(
                "Value for Attribute {attribute} must be within the range of {} to {} in the increments of {} for Item {item}",
                show("from_range"),
                show("to_range"),
                show("increment")
            ),
        ));
    }
    Ok(())
}

/// `validate_item_variant_attributes` untuk varian baru atau yang atributnya berubah.
fn validate_item_variant_attributes(ctx: &mut Ctx<'_>, item: &Item, args: &[(String, String)]) -> Result<()> {
    let template = s(&item.variant_of);
    let numeric: Vec<Row> = child_rows(ctx, ItemVariantAttribute::DOCTYPE, template)?
        .into_iter()
        .filter(|r| flag(r, "numeric_values"))
        .collect();
    let allow_rename = ctx.registry.has("Item Variant Settings")
        && cint(
            &single::get_value(ctx, "Item Variant Settings", "allow_rename_attribute_value")?,
            0,
        ) != 0;
    for (attribute, value) in args {
        if value.is_empty() {
            continue;
        }
        let lower = attribute.to_lowercase();
        if let Some(row) = numeric
            .iter()
            .find(|r| text(r, "attribute").to_lowercase() == lower)
        {
            validate_is_incremental(row, attribute, value, &item.base.name)?;
            continue;
        }
        let values: Vec<String> = find(ctx, "Item Attribute Value", &[])?
            .iter()
            .filter(|r| text(r, "parent").to_lowercase() == lower)
            .map(|r| text(r, "attribute_value").to_string())
            .collect();
        if !values.contains(value) && !allow_rename {
            return Err(Error::validation_kind(
                "InvalidItemAttributeValueError",
                format!(
                    "{} is not a valid Value for Attribute {} of Item {}.",
                    bold(value),
                    bold(attribute),
                    bold(&item.base.name)
                ),
            ));
        }
    }
    Ok(())
}

impl Item {
    fn stock_ledger_created(&self, ctx: &mut Ctx<'_>) -> Result<bool> {
        let filters = [
            ("item_code", Value::from(self.base.name.as_str())),
            ("is_cancelled", Value::from(0)),
        ];
        Ok(!ctx.store.find(StockLedgerEntry::DOCTYPE, &filters)?.is_empty())
    }

    fn has_submitted_assets(&self, ctx: &mut Ctx<'_>) -> Result<bool> {
        let filters = [
            ("item_code", Value::from(self.base.name.as_str())),
            ("docstatus", Value::from(1)),
        ];
        Ok(!find(ctx, "Asset", &filters)?.is_empty())
    }

    fn validate_uom(&mut self, ctx: &mut Ctx<'_>, previous: Option<&Item>) -> Result<()> {
        let mut uoms: Vec<&str> = vec![s(&self.stock_uom)];
        uoms.extend(self.uoms.iter().map(|d| s(&d.uom)));
        erp_setup::controllers::validate_uoms_are_enabled(ctx, &uoms)?;
        let allow_different_uom = ctx.registry.has("Item Variant Settings")
            && cint(
                &single::get_value(ctx, "Item Variant Settings", "allow_different_uom")?,
                0,
            ) != 0;
        let stock_uom = s(&self.stock_uom).to_string();
        if previous.is_some() {
            check_stock_uom_with_bin(ctx, &self.base.name, &stock_uom)?;
        }
        if self.has_variants && !allow_different_uom {
            let variants = ctx.store.find(
                Item::DOCTYPE,
                &[("variant_of", Value::from(self.base.name.as_str()))],
            )?;
            for variant in variants {
                if text(&variant, "stock_uom") != stock_uom {
                    check_stock_uom_with_bin(ctx, text(&variant, "name"), &stock_uom)?;
                }
            }
        }
        if let Some(template) = set(&self.variant_of) {
            if !allow_different_uom {
                let template_uom = item_row(ctx, template)?.map(|r| text(&r, "stock_uom").to_string());
                if template_uom.as_deref() != Some(stock_uom.as_str()) {
                    return throw(format!(
                        "Default Unit of Measure for Variant '{stock_uom}' must be same as in Template '{}'",
                        template_uom.unwrap_or_default()
                    ));
                }
            }
        }
        Ok(())
    }

    fn add_default_uom_in_conversion_factor_table(&mut self, previous: Option<&Item>) {
        if previous.is_some_and(|p| p.stock_uom != self.stock_uom) {
            self.uoms.clear();
        }
        if !self.uoms.iter().any(|d| d.uom == self.stock_uom) {
            self.uoms.push(UomConversionDetail {
                uom: self.stock_uom.clone(),
                conversion_factor: Decimal::ONE,
                ..UomConversionDetail::default()
            });
        }
    }

    fn validate_conversion_factor(&self) -> Result<()> {
        let mut seen: Vec<&str> = Vec::new();
        for (i, d) in self.uoms.iter().enumerate() {
            let uom = s(&d.uom);
            if seen.contains(&uom) {
                return throw(format!(
                    "Unit of Measure {uom} has been entered more than once in Conversion Factor Table"
                ));
            }
            seen.push(uom);
            if !uom.is_empty() && uom == s(&self.stock_uom) && d.conversion_factor != Decimal::ONE {
                return throw(format!(
                    "Conversion factor for default Unit of Measure must be 1 in row {}",
                    i + 1
                ));
            }
        }
        Ok(())
    }

    fn validate_removed_uoms_not_in_item_price(
        &self,
        ctx: &mut Ctx<'_>,
        previous: Option<&Item>,
    ) -> Result<()> {
        let Some(previous) = previous else {
            return Ok(());
        };
        for removed in previous
            .uoms
            .iter()
            .filter(|p| !self.uoms.iter().any(|d| d.uom == p.uom))
        {
            let filters = [
                ("item_code", Value::from(self.base.name.as_str())),
                ("uom", Value::from(s(&removed.uom))),
            ];
            if let Some(price) = ctx.store.find(ItemPrice::DOCTYPE, &filters)?.first() {
                return throw(format!(
                    "UOM {} cannot be removed from the Item as Item Price {} uses it.",
                    bold(s(&removed.uom)),
                    text(price, "name")
                ));
            }
        }
        Ok(())
    }

    fn validate_item_type(&mut self, previous: Option<&Item>) -> Result<()> {
        if self.has_serial_no && !self.is_stock_item && !self.is_fixed_asset {
            return throw("'Has Serial No' cannot be 'Yes' for non-stock item");
        }
        if !self.is_stock_item {
            let stock_changed = previous.is_none_or(|p| p.is_stock_item != self.is_stock_item);
            if stock_changed || previous.is_none_or(|p| p.has_batch_no != self.has_batch_no) {
                self.has_batch_no = false;
            }
            if stock_changed || previous.is_none_or(|p| p.create_new_batch != self.create_new_batch) {
                self.create_new_batch = false;
            }
        }
        if !self.has_serial_no && self.serial_no_series.is_some() {
            self.serial_no_series = None;
        }
        Ok(())
    }

    fn validate_naming_series(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        for (fieldname, target, sample) in SERIES_FIELDS {
            let slot = if *fieldname == "serial_no_series" {
                &mut self.serial_no_series
            } else {
                &mut self.batch_number_series
            };
            let series = s(slot).trim().to_string();
            *slot = (!series.is_empty()).then(|| series.clone());
            if series.is_empty() {
                continue;
            }
            let problems = series_problems(ctx.registry.get(target)?, &series, sample);
            if !problems.is_empty() {
                let meta = ctx.registry.get(Item::DOCTYPE)?;
                return throw(problems_message(meta, fieldname, &series, &problems));
            }
        }
        Ok(())
    }

    fn validate_opening_stock(&self) -> Result<()> {
        if !self.is_stock_item || self.opening_stock.is_zero() {
            return Ok(());
        }
        if self.has_serial_no && set(&self.serial_no_series).is_none() {
            return throw(
                "Serial Number Series is mandatory when entering Opening Stock for a serialized item.",
            );
        }
        if self.has_batch_no && !self.create_new_batch {
            return throw(
                "Enable Automatically Create New Batch when entering Opening Stock for a batched item.",
            );
        }
        Ok(())
    }

    fn validate_shelf_life(&self) -> Result<()> {
        if self.has_batch_no && self.has_expiry_date && self.create_new_batch && self.shelf_life_in_days <= 0
        {
            return throw("Shelf Life In Days must be greater than zero.");
        }
        Ok(())
    }

    fn check_for_active_boms(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(bom) = set(&self.default_bom) else {
            return Ok(());
        };
        if !ctx.registry.has("BOM") {
            return Ok(());
        }
        let bom_item = store::get(ctx.store, "BOM", bom)?.map(|r| text(&r, "item").to_string());
        let ok = bom_item
            .as_deref()
            .is_some_and(|b| b == self.base.name || Some(b) == set(&self.variant_of));
        if !ok {
            return throw(format!(
                "Default BOM ({}) must be active for this item or its template",
                bom_item.unwrap_or_else(|| "None".into())
            ));
        }
        Ok(())
    }

    fn fill_customer_code(&mut self) {
        // Python memakai `set` (urutan acak); di sini urutan pertama muncul.
        let mut codes: Vec<&str> = Vec::new();
        for d in &self.customer_items {
            let code = s(&d.ref_code);
            if !codes.contains(&code) {
                codes.push(code);
            }
        }
        self.customer_code = Some(codes.join(","));
    }

    fn check_item_tax(&self) -> Result<()> {
        let mut seen: Vec<(&str, &str)> = Vec::new();
        for d in &self.taxes {
            let Some(template) = set(&d.item_tax_template) else {
                continue;
            };
            let key = (template, s(&d.tax_category));
            if seen.contains(&key) {
                let category = set(&d.tax_category)
                    .map(|c| format!("for tax category {}", bold(c)))
                    .unwrap_or_default();
                return throw(format!(
                    "{} entered twice {category} in Item Taxes",
                    bold(template)
                ));
            }
            seen.push(key);
        }
        Ok(())
    }

    fn validate_barcode(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let options: Vec<String> = ctx
            .registry
            .get("Item Barcode")?
            .field("barcode_type")
            .and_then(|f| f.options.clone())
            .unwrap_or_default()
            .split('\n')
            .map(str::to_string)
            .collect();
        let name = self.base.name.clone();
        for row in &mut self.barcodes {
            let Some(barcode) = set(&row.barcode).map(str::to_string) else {
                continue;
            };
            let others = ctx
                .store
                .find("Item Barcode", &[("barcode", Value::from(barcode.as_str()))])?;
            if let Some(other) = others.iter().find(|r| text(r, "parent") != name) {
                return throw(format!(
                    "Barcode {barcode} already used in Item {}",
                    text(other, "parent")
                ));
            }
            if !options
                .iter()
                .any(|o| Some(o.as_str()) == row.barcode_type.as_deref())
            {
                row.barcode_type = Some(String::new());
            }
        }
        Ok(())
    }

    fn validate_warehouse_for_reorder(&mut self, ctx: &mut Ctx<'_>, previous: Option<&Item>) -> Result<()> {
        let before: Vec<(String, Option<String>, Option<String>)> = previous
            .map(|p| {
                p.reorder_levels
                    .iter()
                    .map(|d| {
                        (
                            d.base.name.clone(),
                            d.warehouse.clone(),
                            d.warehouse_group.clone(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut seen: Vec<(String, String)> = Vec::new();
        for (i, d) in self.reorder_levels.iter_mut().enumerate() {
            let idx = i + 1;
            if set(&d.warehouse_group).is_none() {
                d.warehouse_group = d.warehouse.clone();
            }
            let key = (
                s(&d.warehouse).to_string(),
                s(&d.material_request_type).to_string(),
            );
            if seen.contains(&key) {
                return Err(Error::validation_kind(
                    "DuplicateReorderRows",
                    format!(
                        "Row #{idx}: A reorder entry already exists for warehouse {} with reorder type {}.",
                        key.0, key.1
                    ),
                ));
            }
            seen.push(key);
            if !d.warehouse_reorder_level.is_zero() && d.warehouse_reorder_qty.is_zero() {
                return throw(format!("Row #{idx}: Please set reorder quantity"));
            }
            let (Some(group), Some(warehouse)) = (set(&d.warehouse_group), set(&d.warehouse)) else {
                continue;
            };
            let unchanged = before.iter().any(|(n, w, g)| {
                !d.base.name.is_empty() && *n == d.base.name && w == &d.warehouse && g == &d.warehouse_group
            });
            if unchanged {
                continue;
            }
            let mut children = vec![group.to_string()];
            if store::get(ctx.store, Warehouse::DOCTYPE, group)?.is_some() {
                children.extend(nestedset::descendants_of(ctx, Warehouse::DOCTYPE, group)?);
            }
            if !children.iter().any(|c| c == warehouse) {
                return throw(format!(
                    "Row #{idx}: The warehouse {} is not a child warehouse of a group warehouse {}",
                    bold(warehouse),
                    bold(group)
                ));
            }
        }
        Ok(())
    }

    fn validate_variant(&self, ctx: &mut Ctx<'_>, previous: Option<&Item>) -> Result<()> {
        let Some(template) = set(&self.variant_of) else {
            return Ok(());
        };
        let row = item_row(ctx, template)?.unwrap_or_default();
        if !flag(&row, "has_variants") {
            return throw(format!("Item {} is not a template item.", bold(template)));
        }
        if text(&row, "variant_based_on") != "Item Attribute" && !text(&row, "variant_based_on").is_empty() {
            return Ok(());
        }
        let template_attributes = child_rows(ctx, ItemVariantAttribute::DOCTYPE, template)?;
        for d in &self.attributes {
            let saved = previous.is_some_and(|p| {
                p.attributes
                    .iter()
                    .any(|r| r.attribute == d.attribute && r.attribute_value == d.attribute_value)
            });
            if saved {
                continue;
            }
            let attribute = s(&d.attribute);
            let Some(own) = template_attributes
                .iter()
                .find(|r| text(r, "attribute") == attribute)
            else {
                return throw(format!(
                    "Attribute {} is not valid for the selected template.",
                    bold(attribute)
                ));
            };
            if flag(own, "disabled") {
                return throw(format!("Attribute {} is disabled.", bold(attribute)));
            }
            if let Some(value) = set(&d.attribute_value) {
                let filters = [
                    ("parent", Value::from(attribute)),
                    ("attribute_value", Value::from(value)),
                ];
                if !flag(own, "numeric_values") && find(ctx, "Item Attribute Value", &filters)?.is_empty() {
                    return throw(format!(
                        "Attribute Value {} is not valid for the selected attribute {}.",
                        bold(value),
                        bold(attribute)
                    ));
                }
            }
        }
        Ok(())
    }

    fn validate_has_variants(&self, ctx: &mut Ctx<'_>, previous: Option<&Item>) -> Result<()> {
        let Some(previous) = previous else {
            return Ok(());
        };
        if !self.has_variants && previous.has_variants {
            let variants = ctx.store.find(
                Item::DOCTYPE,
                &[("variant_of", Value::from(self.base.name.as_str()))],
            )?;
            if !variants.is_empty() {
                return throw("Item has variants.");
            }
        }
        Ok(())
    }

    fn validate_attributes_in_variants(&self, ctx: &mut Ctx<'_>, previous: Option<&Item>) -> Result<()> {
        let Some(previous) = previous.filter(|_| self.has_variants) else {
            return Ok(());
        };
        let own: Vec<&str> = self.attributes.iter().map(|a| s(&a.attribute)).collect();
        let deleted: Vec<&str> = previous
            .attributes
            .iter()
            .map(|a| s(&a.attribute))
            .filter(|a| !own.contains(a))
            .collect();
        if deleted.is_empty() {
            return Ok(());
        }
        let variants = ctx.store.find(
            Item::DOCTYPE,
            &[("variant_of", Value::from(self.base.name.as_str()))],
        )?;
        let mut rows = String::new();
        for variant in variants {
            let name = text(&variant, "name").to_string();
            let mut missing: Vec<String> = child_rows(ctx, ItemVariantAttribute::DOCTYPE, &name)?
                .iter()
                .map(|r| text(r, "attribute").to_string())
                .filter(|a| deleted.contains(&a.as_str()))
                .collect();
            if missing.is_empty() {
                continue;
            }
            missing.sort();
            rows.push_str(&format!(
                "<tr>\n\t\t\t\t<td><a href='/app/item/{name}'>{}</a></td>\n\t\t\t\t<td>{}</td>\n\t\t\t</tr>",
                bold(&name),
                missing.join("<br>")
            ));
        }
        if rows.is_empty() {
            return Ok(());
        }
        throw(format!(
            "\n\t\t\t<div>The following deleted attributes exist in Variants but not in the Template. You can either delete the Variants or keep the attribute(s) in template.</div><br>\n\t\t\t<table class=\"table\">\n\t\t\t\t<thead>\n\t\t\t\t\t<td>Variant Items</td>\n\t\t\t\t\t<td>Attributes</td>\n\t\t\t\t</thead>\n\t\t\t\t{rows}\n\t\t\t</table>\n\t\t"
        ))
    }

    fn validate_stock_exists_for_template_item(
        &self,
        ctx: &mut Ctx<'_>,
        previous: Option<&Item>,
    ) -> Result<()> {
        let Some(previous) = previous else {
            return Ok(());
        };
        if !self.stock_ledger_created(ctx)? {
            return Ok(());
        }
        if previous.has_variants != self.has_variants || previous.variant_of != self.variant_of {
            return Err(Error::validation_kind(
                "StockExistsForTemplate",
                "Cannot change Variant properties after stock transaction. You will have to make a new Item to do this.",
            ));
        }
        let same = |a: &ItemVariantAttribute, b: &ItemVariantAttribute| {
            (
                &a.attribute,
                &a.attribute_value,
                a.numeric_values,
                a.from_range,
                a.to_range,
                a.increment,
            ) == (
                &b.attribute,
                &b.attribute_value,
                b.numeric_values,
                b.from_range,
                b.to_range,
                b.increment,
            )
        };
        let unchanged = previous.attributes.len() == self.attributes.len()
            && previous
                .attributes
                .iter()
                .zip(&self.attributes)
                .all(|(a, b)| same(a, b));
        if (self.has_variants || self.variant_of.is_some()) && !unchanged {
            return throw(
                "Cannot change Attributes after stock transaction. Make a new Item and transfer stock to the new Item",
            );
        }
        Ok(())
    }

    fn validate_attributes(&mut self) -> Result<()> {
        if !(self.has_variants || set(&self.variant_of).is_some()) {
            return Ok(());
        }
        if set(&self.variant_based_on).is_none() {
            self.variant_based_on = Some("Item Attribute".into());
        }
        if s(&self.variant_based_on) == "Item Attribute" {
            if self.attributes.is_empty() {
                return throw("Attribute table is mandatory");
            }
            let mut seen: Vec<&str> = Vec::new();
            for d in &self.attributes {
                let attribute = s(&d.attribute);
                if seen.contains(&attribute) {
                    return throw(format!(
                        "Attribute {attribute} selected multiple times in Attributes Table"
                    ));
                }
                seen.push(attribute);
            }
        }
        Ok(())
    }

    fn validate_variant_attributes(&mut self, ctx: &mut Ctx<'_>, previous: Option<&Item>) -> Result<()> {
        let Some(template) = set(&self.variant_of).map(str::to_string) else {
            return Ok(());
        };
        if s(&self.variant_based_on) != "Item Attribute" {
            return Ok(());
        }
        let values = |item: &Item| -> Vec<(String, String)> {
            item.attributes
                .iter()
                .map(|d| (s(&d.attribute).to_string(), s(&d.attribute_value).to_string()))
                .collect()
        };
        if previous.is_some_and(|p| values(p) == values(self)) {
            return Ok(());
        }
        self.attributes
            .retain(|d| !s(&d.attribute_value).trim().is_empty());
        for (i, d) in self.attributes.iter_mut().enumerate() {
            d.base.idx = i64::try_from(i + 1).unwrap_or(0);
        }
        let args = values(self);
        if args.is_empty() {
            return throw("Please specify at least one attribute in the Attributes table");
        }
        if let Some(variant) = find_variant(ctx, &template, &args, &self.base.name)? {
            return Err(Error::validation_kind(
                "ItemVariantExistsError",
                format!("Item variant {variant} exists with same attributes"),
            ));
        }
        validate_item_variant_attributes(ctx, self, &args)?;
        for d in &mut self.attributes {
            d.variant_of = Some(template.clone());
        }
        Ok(())
    }

    fn validate_variant_based_on_change(&self, ctx: &mut Ctx<'_>, previous: Option<&Item>) -> Result<()> {
        let Some(previous) = previous else {
            return Ok(());
        };
        let has_variant_items = self.has_variants
            && !ctx
                .store
                .find(
                    Item::DOCTYPE,
                    &[("variant_of", Value::from(self.base.name.as_str()))],
                )?
                .is_empty();
        if (set(&self.variant_of).is_some() || has_variant_items)
            && self.variant_based_on != previous.variant_based_on
        {
            return throw("Variant Based On cannot be changed");
        }
        Ok(())
    }

    fn validate_fixed_asset(&self, ctx: &mut Ctx<'_>, previous: Option<&Item>) -> Result<()> {
        if self.is_fixed_asset {
            if self.is_stock_item {
                return throw("Fixed Asset Item must be a non-stock item.");
            }
            if set(&self.asset_category).is_none() {
                return throw("Asset Category is mandatory for Fixed Asset item");
            }
            if self.stock_ledger_created(ctx)? {
                return throw("Cannot be a fixed asset item as Stock Ledger is created.");
            }
        }
        if !self.is_fixed_asset && previous.is_some() && self.has_submitted_assets(ctx)? {
            return throw("\"Is Fixed Asset\" cannot be unchecked, as Asset record exists against the item");
        }
        Ok(())
    }

    fn validate_retain_sample(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        // clear_retain_sample
        if !self.has_batch_no {
            self.retain_sample = false;
        }
        if !self.retain_sample {
            self.sample_quantity = 0;
        }
        if self.retain_sample {
            let companies = find(ctx, "Company", &[])?;
            if !companies
                .iter()
                .any(|c| !text(c, "sample_retention_warehouse").is_empty())
            {
                return throw("Please select Sample Retention Warehouse in Company first");
            }
        }
        Ok(())
    }

    fn validate_uom_conversion_factor(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let stock_uom = s(&self.stock_uom).to_string();
        for (i, d) in self.uoms.iter_mut().enumerate() {
            if d.conversion_factor.is_zero() {
                d.conversion_factor = uom_conversion_factor(ctx, s(&d.uom), &stock_uom)?.unwrap_or_default();
            }
            if d.conversion_factor <= Decimal::ZERO {
                return throw(format!(
                    "Row {}: Conversion Factor must be greater than zero.",
                    i + 1
                ));
            }
        }
        Ok(())
    }

    fn validate_default_uoms(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !stock_setting_on(ctx, "allow_uom_with_conversion_rate_defined_in_item")? {
            return Ok(());
        }
        for (label, uom) in [
            ("Default Sales Unit of Measure", &self.sales_uom),
            ("Default Purchase Unit of Measure", &self.purchase_uom),
        ] {
            let Some(uom) = set(uom) else { continue };
            let allowed = uom == s(&self.stock_uom) || self.uoms.iter().any(|d| s(&d.uom) == uom);
            if !allowed {
                return throw(format!(
                    "{label} {} has no conversion factor in this Item. Add it to the UOMs table, or disable {} in Stock Settings.",
                    bold(uom),
                    bold("Allow UOM with conversion rate defined in Item")
                ));
            }
        }
        Ok(())
    }

    fn validate_customer_provided_part(&mut self) -> Result<()> {
        if self.is_customer_provided_item {
            if self.is_purchase_item {
                return throw("\"Customer Provided Item\" cannot be Purchase Item also");
            }
            if !self.valuation_rate.is_zero() {
                return throw("\"Customer Provided Item\" cannot have Valuation Rate");
            }
            self.default_material_request_type = Some("Customer Provided".into());
        }
        Ok(())
    }

    fn update_defaults_from_item_group(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(group) = set(&self.item_group).map(str::to_string) else {
            return Ok(());
        };
        if !self.item_defaults.is_empty() {
            return Ok(());
        }
        let filters = [
            ("parenttype", Value::from("Item Group")),
            ("parent", Value::from(group.as_str())),
        ];
        let mut rows = find(ctx, "Item Default", &filters)?;
        rows.sort_by_key(|r| r.get("idx").map_or(0, |v| cint(v, 0)));
        if !rows.is_empty() {
            for mut row in rows {
                // `frappe.copy_doc`: tanpa nama dan induk
                for key in [
                    "name",
                    "parent",
                    "parentfield",
                    "parenttype",
                    "idx",
                    "creation",
                    "modified",
                ] {
                    row.remove(key);
                }
                self.item_defaults.push(Value::Object(row));
            }
            return Ok(());
        }
        let company = defaults::get_default(ctx, "company", "__default")?.unwrap_or_default();
        let warehouse = defaults::get_default(ctx, "default_warehouse", "__default")?.unwrap_or_default();
        if !company.is_empty() && !warehouse.is_empty() {
            let owner = store::get(ctx.store, Warehouse::DOCTYPE, &warehouse)?
                .map(|w| text(&w, "company").to_string());
            if owner.as_deref() == Some(company.as_str()) {
                self.item_defaults
                    .push(serde_json::json!({"company": company, "default_warehouse": warehouse}));
            }
        }
        Ok(())
    }

    fn validate_item_defaults(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let field = |row: &Value, key: &str| row.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        let mut companies: Vec<String> = self.item_defaults.iter().map(|r| field(r, "company")).collect();
        companies.sort();
        companies.dedup();
        if companies.len() != self.item_defaults.len() {
            return throw("Cannot set multiple Item Defaults for a company.");
        }
        let links: Vec<(String, String)> = if ctx.registry.has("Item Default") {
            ctx.registry
                .get("Item Default")?
                .link_fields()
                .filter(|(_, target)| ["Warehouse", "Cost Center", "Account"].contains(target))
                .map(|(f, target)| (target.to_string(), f.fieldname.clone()))
                .collect()
        } else {
            Vec::new()
        };
        for (i, row) in self.item_defaults.iter().enumerate() {
            let idx = row
                .get("idx")
                .map_or(i64::try_from(i + 1).unwrap_or(0), |v| cint(v, 0));
            let company = field(row, "company");
            for (doctype, fieldname) in &links {
                let value = field(row, fieldname);
                if value.is_empty() || !ctx.registry.has(doctype) {
                    continue;
                }
                let owner = store::get(ctx.store, doctype, &value)?.map(|r| text(&r, "company").to_string());
                if owner.is_some_and(|o| !o.is_empty() && o != company) {
                    return throw(format!(
                        "Row #{idx}: {doctype} {} does not belong to Company {}. Please select valid {}.",
                        bold(&value),
                        bold(&company),
                        bold(&unscrub(fieldname))
                    ));
                }
            }
            let inventory = field(row, "default_inventory_account");
            if !inventory.is_empty() && ctx.registry.has("Account") {
                let account = store::get(ctx.store, "Account", &inventory)?.unwrap_or_default();
                if text(&account, "account_type") != "Stock" || flag(&account, "is_group") {
                    return throw(format!(
                        "Row #{idx}: Default Inventory Account {} must be a Stock account that is not a group.",
                        bold(&inventory)
                    ));
                }
            }
            if ctx.registry.has("Account") && ctx.registry.has("Company") {
                let currency = store::get(ctx.store, "Company", &company)?
                    .map(|c| text(&c, "default_currency").to_string())
                    .unwrap_or_default();
                for (fieldname, label) in [
                    ("purchase_expense_account", "Purchase Expense Account"),
                    (
                        "purchase_expense_contra_account",
                        "Purchase Expense Contra Account",
                    ),
                    (
                        "expenses_added_to_stock_account",
                        "Expenses Added to Stock Account",
                    ),
                    (
                        "expenses_added_to_stock_contra_account",
                        "Expenses Added to Stock Contra Account",
                    ),
                ] {
                    let account = field(row, fieldname);
                    if account.is_empty() {
                        continue;
                    }
                    let own = store::get(ctx.store, "Account", &account)?
                        .map(|a| text(&a, "account_currency").to_string());
                    if own.as_deref() != Some(currency.as_str()) {
                        let label = ctx
                            .registry
                            .get("Item Default")
                            .ok()
                            .and_then(|m| m.field(fieldname))
                            .and_then(|f| f.label.clone())
                            .unwrap_or_else(|| label.to_string());
                        return throw(format!(
                            "Row #{idx}: {label} {} must be in the company currency {}.",
                            bold(&account),
                            bold(&currency)
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    fn validate_serial_and_batch_no_enabled(&self, ctx: &mut Ctx<'_>, previous: Option<&Item>) -> Result<()> {
        if stock_setting_on(ctx, "enable_serial_and_batch_no_for_item")? {
            return Ok(());
        }
        for (label, now, before) in [
            (
                "Has Serial No",
                self.has_serial_no,
                previous.map(|p| p.has_serial_no),
            ),
            (
                "Has Batch No",
                self.has_batch_no,
                previous.map(|p| p.has_batch_no),
            ),
        ] {
            if now && before != Some(true) {
                return throw(format!(
                    "Cannot enable {} as {} is disabled in Stock Settings",
                    bold(label),
                    bold("Activate Serial / Batch No for Item")
                ));
            }
        }
        Ok(())
    }

    /// `_get_linked_submitted_documents`.
    fn linked_submitted_document(
        &self,
        ctx: &mut Ctx<'_>,
        stock_item_changed: bool,
    ) -> Result<Option<(String, String)>> {
        let name = self.base.name.as_str();
        let mut doctypes = vec![
            "Delivery Note Item",
            "Sales Invoice Item",
            "POS Invoice Item",
            "Purchase Receipt Item",
            "Purchase Invoice Item",
            "Stock Entry Detail",
            "Stock Reconciliation Item",
        ];
        if stock_item_changed {
            doctypes.extend([
                "Sales Order Item",
                "Purchase Order Item",
                "Material Request Item",
                "Work Order Item",
                "Product Bundle",
                "BOM",
            ]);
        }
        for doctype in doctypes {
            let found = match doctype {
                "Product Bundle" => find(
                    ctx,
                    doctype,
                    &[
                        ("new_item_code", Value::from(name)),
                        ("is_active", Value::from(1)),
                        ("docstatus", Value::from(1)),
                    ],
                )?
                .first()
                .map(|r| (doctype.to_string(), text(r, "new_item_code").to_string())),
                "BOM" => find(
                    ctx,
                    doctype,
                    &[("item", Value::from(name)), ("docstatus", Value::from(1))],
                )?
                .first()
                .map(|r| (doctype.to_string(), text(r, "name").to_string())),
                "Purchase Invoice Item" | "Sales Invoice Item" if !stock_item_changed => {
                    let filters = [("item_code", Value::from(name)), ("is_cancelled", Value::from(0))];
                    ctx.store
                        .find(StockLedgerEntry::DOCTYPE, &filters)?
                        .first()
                        .map(|r| {
                            (
                                text(r, "voucher_type").to_string(),
                                text(r, "voucher_no").to_string(),
                            )
                        })
                }
                _ => find(
                    ctx,
                    doctype,
                    &[("item_code", Value::from(name)), ("docstatus", Value::from(1))],
                )?
                .first()
                .map(|r| (text(r, "parenttype").to_string(), text(r, "parent").to_string())),
            };
            if found.is_some() {
                return Ok(found);
            }
        }
        Ok(None)
    }

    fn cant_change(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(saved) = item_row(ctx, &self.base.name)? else {
            return Ok(());
        };
        let mut saved_method = text(&saved, "valuation_method").to_string();
        if saved_method.is_empty() && set(&self.valuation_method).is_some() {
            saved_method = stock_setting(ctx, "valuation_method")?
                .as_str()
                .filter(|m| !m.is_empty())
                .unwrap_or("FIFO")
                .to_string();
        }
        let mut changed: Vec<(&str, &str)> = Vec::new();
        for (field, label, now) in [
            ("has_serial_no", "Has Serial No", self.has_serial_no),
            ("is_stock_item", "Maintain Stock", self.is_stock_item),
            (
                "is_customer_provided_item",
                "Is Customer Provided Item",
                self.is_customer_provided_item,
            ),
            ("has_batch_no", "Has Batch No", self.has_batch_no),
        ] {
            if flag(&saved, field) != now {
                changed.push((field, label));
            }
        }
        if s(&self.valuation_method) != saved_method && s(&self.valuation_method) != "Moving Average" {
            changed.push(("valuation_method", "Valuation Method"));
        }
        // urutan `restricted_fields` Python
        let order = [
            "has_serial_no",
            "is_stock_item",
            "is_customer_provided_item",
            "valuation_method",
            "has_batch_no",
        ];
        changed.sort_by_key(|(f, _)| order.iter().position(|o| o == f));
        if changed.is_empty() {
            return Ok(());
        }
        let stock_item_changed = changed.iter().any(|(f, _)| *f == "is_stock_item");
        if let Some((doctype, docname)) = self.linked_submitted_document(ctx, stock_item_changed)? {
            let labels: Vec<String> = changed.iter().map(|(_, l)| bold(l)).collect();
            return throw(format!(
                "As there are existing submitted transactions against item {}, you can not change the value of {}.<br>Example of a linked document: {doctype} {docname}",
                self.base.name,
                labels.join(", ")
            ));
        }
        Ok(())
    }

    fn validate_serialized_change_with_bundle(
        &self,
        ctx: &mut Ctx<'_>,
        previous: Option<&Item>,
    ) -> Result<()> {
        let Some(previous) = previous else {
            return Ok(());
        };
        if self.has_serial_no || !previous.has_serial_no {
            return Ok(());
        }
        let bundles = find(
            ctx,
            "Serial and Batch Bundle",
            &[("item_code", Value::from(self.base.name.as_str()))],
        )?;
        if bundles
            .iter()
            .any(|b| b.get("docstatus").map_or(0, |v| cint(v, 0)) < 2)
        {
            return throw(format!(
                "Cannot change Item {} from serialized to non-serialized because a Serial and Batch Bundle exists for it. Please delete or cancel the Serial and Batch Bundle first.",
                bold(&self.base.name)
            ));
        }
        Ok(())
    }

    fn validate_serial_no_wise_valuation(&self, ctx: &mut Ctx<'_>, previous: Option<&Item>) -> Result<()> {
        let Some(previous) = previous else {
            return Ok(());
        };
        if !self.use_serial_no_wise_valuation || previous.use_serial_no_wise_valuation {
            return Ok(());
        }
        let serials = find(
            ctx,
            "Serial No",
            &[("item_code", Value::from(self.base.name.as_str()))],
        )?;
        if !serials.is_empty() {
            return throw(format!(
                "Serial No Wise Valuation cannot be enabled for Item {} because Serial Nos already exist for it. Valuation for those Serial Nos was not tracked, so enabling it now would value outward entries incorrectly.",
                bold(&self.base.name)
            ));
        }
        Ok(())
    }

    fn set_valuation_method_for_serial_no_wise_valuation(
        &mut self,
        ctx: &mut Ctx<'_>,
        previous: Option<&Item>,
    ) -> Result<()> {
        if !self.has_serial_no || self.use_serial_no_wise_valuation {
            return Ok(());
        }
        if previous.is_some_and(|p| !p.use_serial_no_wise_valuation) {
            return Ok(());
        }
        if !self.stock_ledger_created(ctx)? {
            return Ok(());
        }
        let changed = previous.is_some_and(|p| p.valuation_method != self.valuation_method);
        if changed && ["FIFO", "LIFO", "Standard Cost"].contains(&s(&self.valuation_method)) {
            return throw(format!(
                "Valuation Method for Item {} must be Moving Average because Serial No Wise Valuation is disabled. Enable Serial No Wise Valuation to use FIFO, LIFO or Standard Cost.",
                bold(&self.base.name)
            ));
        }
        self.valuation_method = Some("Moving Average".into());
        Ok(())
    }

    fn validate_standard_cost_change(&self, ctx: &mut Ctx<'_>, previous: Option<&Item>) -> Result<()> {
        let Some(previous) = previous.filter(|p| p.valuation_method != self.valuation_method) else {
            return Ok(());
        };
        let standard = |m: &Option<String>| s(m) == "Standard Cost";
        if (standard(&previous.valuation_method) || standard(&self.valuation_method))
            && self.stock_ledger_created(ctx)?
        {
            return throw(format!(
                "Valuation Method cannot be changed to or from 'Standard Cost' for {} because stock transactions already exist for it.",
                bold(&self.base.name)
            ));
        }
        Ok(())
    }

    fn validate_item_tax_net_rate_range(&self) -> Result<()> {
        for (i, tax) in self.taxes.iter().enumerate() {
            if tax.maximum_net_rate < tax.minimum_net_rate {
                return throw(format!(
                    "Taxes row #{}: {} cannot be smaller than {}",
                    i + 1,
                    bold("Maximum Net Rate"),
                    bold("Minimum Net Rate")
                ));
            }
        }
        Ok(())
    }
}

fn unscrub(fieldname: &str) -> String {
    fieldname
        .split('_')
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl Controller for Item {
    fn autoname(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let by = defaults::get_default(ctx, "item_naming_by", "__default")?;
        if by.as_deref() == Some("Naming Series") {
            if set(&self.variant_of).is_some() {
                if set(&self.item_code).is_none() {
                    return throw("Automatic Item Code for variants is not supported yet");
                }
            } else {
                if set(&self.naming_series).is_none() {
                    let default = ctx
                        .registry
                        .get(Item::DOCTYPE)?
                        .field("naming_series")
                        .and_then(|f| f.options.clone())
                        .and_then(|o| {
                            o.lines()
                                .map(str::trim)
                                .find(|l| !l.is_empty())
                                .map(str::to_string)
                        });
                    self.naming_series = default;
                }
                let row = match serde_json::to_value(&*self)? {
                    Value::Object(row) => row,
                    _ => Row::new(),
                };
                let series = s(&self.naming_series).to_string();
                self.base.name = naming::make_autoname(ctx, &series, &row)?;
                self.item_code = Some(self.base.name.clone());
            }
        }
        let code = s(&self.item_code).trim().to_string();
        self.item_code = Some(code.clone());
        self.base.name = code;
        Ok(())
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let previous = document::previous(ctx, &*self)?;
        let previous = previous.as_ref();
        if set(&self.item_name).is_none() {
            self.item_name = self.item_code.clone();
        }
        self.validate_uom(ctx, previous)?;
        self.add_default_uom_in_conversion_factor_table(previous);
        self.validate_conversion_factor()?;
        self.validate_removed_uoms_not_in_item_price(ctx, previous)?;
        self.validate_item_type(previous)?;
        self.validate_naming_series(ctx)?;
        if previous.is_none() {
            self.validate_opening_stock()?;
        }
        self.validate_shelf_life()?;
        self.check_for_active_boms(ctx)?;
        self.fill_customer_code();
        self.check_item_tax()?;
        self.validate_barcode(ctx)?;
        self.validate_warehouse_for_reorder(ctx, previous)?;
        self.validate_variant(ctx, previous)?;
        self.validate_has_variants(ctx, previous)?;
        self.validate_attributes_in_variants(ctx, previous)?;
        self.validate_stock_exists_for_template_item(ctx, previous)?;
        self.validate_attributes()?;
        self.validate_variant_attributes(ctx, previous)?;
        self.validate_variant_based_on_change(ctx, previous)?;
        self.validate_fixed_asset(ctx, previous)?;
        // `clear_retain_sample` lebih dulu, sehingga cek "Retain Sample is based on batch" Python tidak pernah kena
        self.validate_retain_sample(ctx)?;
        self.validate_uom_conversion_factor(ctx)?;
        self.validate_default_uoms(ctx)?;
        self.validate_customer_provided_part()?;
        self.update_defaults_from_item_group(ctx)?;
        self.validate_item_defaults(ctx)?;
        self.validate_serial_and_batch_no_enabled(ctx, previous)?;
        if previous.is_some() {
            self.cant_change(ctx)?;
        }
        self.validate_serialized_change_with_bundle(ctx, previous)?;
        self.validate_serial_no_wise_valuation(ctx, previous)?;
        self.set_valuation_method_for_serial_no_wise_valuation(ctx, previous)?;
        self.validate_standard_cost_change(ctx, previous)?;
        self.validate_item_tax_net_rate_range()
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        // update_item_price (hanya untuk Item yang sudah ada sebelumnya)
        if document::previous(ctx, &*self)?.is_none() {
            return Ok(());
        }
        let prices = ctx.store.find(
            ItemPrice::DOCTYPE,
            &[("item_code", Value::from(self.base.name.as_str()))],
        )?;
        for price in prices {
            store::set_value(
                ctx.store,
                ItemPrice::DOCTYPE,
                text(&price, "name"),
                &[
                    ("item_name", Value::from(s(&self.item_name))),
                    ("item_description", Value::from(s(&self.description))),
                    ("brand", self.brand.clone().map_or(Value::Null, Value::from)),
                ],
            )?;
        }
        Ok(())
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let filters = [("item_code", Value::from(self.base.name.as_str()))];
        ctx.store.delete(crate::Bin::DOCTYPE, &filters)?;
        ctx.store.delete(ItemPrice::DOCTYPE, &filters)?;
        let variants = ctx.store.find(
            Item::DOCTYPE,
            &[("variant_of", Value::from(self.base.name.as_str()))],
        )?;
        for variant in variants {
            document::delete::<Item>(ctx, text(&variant, "name"))?;
        }
        Ok(())
    }
}
