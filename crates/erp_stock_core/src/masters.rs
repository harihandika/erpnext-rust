//! Master stok (STK-02): Price List, Item Price, Item Attribute, Item Alternative, Item Manufacturer, Item Lead
//! Time, Quality Inspection Template, Shipment Parcel Template, Stock Entry Type, Warehouse Type, dan master
//! sederhana.

use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::rust_decimal::prelude::ToPrimitive;
use frappe_core::meta::serde_json::Value;
use frappe_core::num::cint;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result, single};

use crate::*;

fn set(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

fn s(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("")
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

fn item_row(ctx: &mut Ctx<'_>, item_code: &str) -> Result<Row> {
    Ok(store::get(ctx.store, "Item", item_code)?.unwrap_or_default())
}

/// Ubah semua baris yang cocok, kecuali `except`.
fn set_where(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    filters: &[(&str, Value)],
    except: &str,
    values: &[(&str, Value)],
) -> Result<()> {
    for row in ctx.store.find(doctype, filters)? {
        let name = text(&row, "name");
        if name != except {
            store::set_value(ctx.store, doctype, name, values)?;
        }
    }
    Ok(())
}

/// Setting default price list (modul Selling/Buying), bila sudah didaftarkan.
const PRICE_LIST_SETTINGS: [(&str, &str, &str); 2] = [
    ("selling", "Selling Settings", "selling_price_list"),
    ("buying", "Buying Settings", "buying_price_list"),
];

impl Controller for PriceList {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !self.buying && !self.selling {
            return throw("Price List must be applicable for Buying or Selling");
        }
        let Some(previous) = document::previous(ctx, &*self)? else {
            return Ok(());
        };
        if previous.currency != self.currency {
            let filters = [("price_list", Value::from(self.base.name.as_str()))];
            let prices = ctx.store.find(ItemPrice::DOCTYPE, &filters)?.len();
            if prices > 0 {
                return throw(format!(
                    "Currency of Price List {} cannot be changed because it has {prices} Item Prices in {}. Create a new Price List for {} instead.",
                    self.base.name,
                    s(&previous.currency),
                    s(&self.currency)
                ));
            }
        }
        for (side, settings, field) in PRICE_LIST_SETTINGS {
            let (now, before, label) = if side == "selling" {
                (self.selling, previous.selling, "Selling")
            } else {
                (self.buying, previous.buying, "Buying")
            };
            if !now
                && before
                && ctx.registry.has(settings)
                && single::get_value(ctx, settings, field)?.as_str() == Some(self.base.name.as_str())
            {
                return throw(format!(
                    "Price List {} is the default in {settings}, so it must stay applicable for {label}",
                    self.base.name
                ));
            }
        }
        Ok(())
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        // set_default_if_missing
        let side = if self.selling { 0 } else { 1 };
        let (_, settings, field) = PRICE_LIST_SETTINGS[side];
        if ctx.registry.has(settings)
            && single::get_value(ctx, settings, field)?
                .as_str()
                .is_none_or(str::is_empty)
        {
            single::set_value(ctx, settings, &[(field, Value::from(self.base.name.as_str()))])?;
        }
        // update_item_price
        let filters = [("price_list", Value::from(self.base.name.as_str()))];
        set_where(
            ctx,
            ItemPrice::DOCTYPE,
            &filters,
            "",
            &[
                ("currency", Value::from(s(&self.currency))),
                ("buying", Value::from(i32::from(self.buying))),
                ("selling", Value::from(i32::from(self.selling))),
            ],
        )
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        for (_, settings, field) in PRICE_LIST_SETTINGS {
            if ctx.registry.has(settings)
                && single::get_value(ctx, settings, field)?.as_str() == Some(self.base.name.as_str())
            {
                single::set_value(ctx, settings, &[(field, Value::Null)])?;
            }
        }
        Ok(())
    }
}

impl Controller for ItemPrice {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let item_code = s(&self.item_code).to_string();
        let Some(item) = store::get(ctx.store, "Item", &item_code)? else {
            return throw(format!("Item {item_code} not found."));
        };
        if let Some(uom) = set(&self.uom) {
            let filters = [
                ("parenttype", Value::from("Item")),
                ("parent", Value::from(item_code.as_str())),
                ("uom", Value::from(uom)),
            ];
            if ctx.store.find(UomConversionDetail::DOCTYPE, &filters)?.is_empty() {
                return throw(format!("UOM {uom} not found in Item {item_code}"));
            }
        }
        if let (Some(from), Some(to)) = (self.valid_from, self.valid_upto) {
            if from > to {
                return throw("Valid Up To must be after Valid From");
            }
        }
        // update_price_list_details
        if let Some(price_list) = set(&self.price_list) {
            let row = store::get(ctx.store, PriceList::DOCTYPE, price_list)?.filter(|r| flag(r, "enabled"));
            let Some(row) = row else {
                return throw(format!(
                    "The price list {price_list} does not exist or is disabled"
                ));
            };
            self.buying = flag(&row, "buying");
            self.selling = flag(&row, "selling");
            self.currency = Some(text(&row, "currency").to_string());
        }
        // clear_party_not_applicable
        if self.selling && !self.buying {
            self.supplier = None;
        }
        if self.buying && !self.selling {
            self.customer = None;
        }
        // update_item_details
        self.item_name = Some(text(&item, "item_name").to_string());
        self.item_description = Some(text(&item, "description").to_string());
        // validate_batch
        if let Some(batch) = set(&self.batch_no) {
            let owner = store::get(ctx.store, "Batch", batch)?;
            if owner.as_ref().map(|r| text(r, "item")) != Some(item_code.as_str()) {
                return throw(format!("Batch {batch} does not belong to Item {item_code}"));
            }
        }
        // check_duplicates
        let filters = [
            ("item_code", Value::from(item_code.as_str())),
            ("price_list", Value::from(s(&self.price_list))),
        ];
        let date = |d: Option<frappe_core::meta::chrono::NaiveDate>| {
            d.map_or_else(String::new, |d| d.format("%Y-%m-%d").to_string())
        };
        let valid_from = date(self.valid_from);
        let wanted = [
            ("uom", s(&self.uom)),
            ("valid_from", valid_from.as_str()),
            ("customer", s(&self.customer)),
            ("supplier", s(&self.supplier)),
            ("batch_no", s(&self.batch_no)),
        ];
        let duplicate = ctx.store.find(Self::DOCTYPE, &filters)?.iter().any(|row| {
            text(row, "name") != self.base.name
                && wanted.iter().all(|(k, v)| text(row, k) == *v)
                && row.get("packing_unit").map_or(0, |v| cint(v, 0)) == self.packing_unit
        });
        if duplicate {
            return Err(Error::validation_kind(
                "ItemPriceDuplicateItem",
                "Item Price appears multiple times based on Price List, Supplier/Customer, Currency, Item, Batch, UOM, Qty, and Dates.",
            ));
        }
        if flag(&item, "has_variants") {
            return throw(format!(
                "Item Price cannot be created for the template item {item_code}"
            ));
        }
        Ok(())
    }

    fn before_save(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        self.reference = set(&self.customer)
            .or_else(|| set(&self.supplier))
            .map(str::to_string);
        Ok(())
    }
}

impl Controller for ItemAttribute {
    // Perubahan pada varian item (nama kode, nilai terpakai) diport bersama Item varian.
    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        if self.numeric_values {
            self.item_attribute_values.clear();
            if self.from_range >= self.to_range {
                return throw("From Range has to be less than To Range");
            }
            if self.increment <= Decimal::ZERO {
                return Err(Error::validation_kind(
                    "ItemAttributeIncrementError",
                    "Increment must be greater than 0",
                ));
            }
        } else {
            self.from_range = Decimal::ZERO;
            self.to_range = Decimal::ZERO;
            self.increment = Decimal::ZERO;
        }
        let (mut values, mut abbrs) = (Vec::new(), Vec::new());
        for row in &self.item_attribute_values {
            let value = s(&row.attribute_value).to_lowercase();
            if values.contains(&value) {
                return throw(format!(
                    "Attribute value: {} must appear only once",
                    s(&row.attribute_value)
                ));
            }
            values.push(value);
            let abbr = s(&row.abbr).to_lowercase();
            if abbrs.contains(&abbr) {
                return throw(format!("Abbreviation: {} must appear only once", s(&row.abbr)));
            }
            abbrs.push(abbr);
        }
        Ok(())
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let changed = document::previous(ctx, &*self)?.is_none_or(|p| p.disabled != self.disabled);
        if changed && ctx.registry.has("Item Variant Attribute") {
            set_where(
                ctx,
                "Item Variant Attribute",
                &[("attribute", Value::from(self.base.name.as_str()))],
                "",
                &[("disabled", Value::from(i32::from(self.disabled)))],
            )?;
        }
        Ok(())
    }
}

impl ItemManufacturer {
    /// `clear_item_default`: kosongkan default di Item bila masih menunjuk baris ini.
    fn clear_item_default(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let item_code = s(&self.item_code);
        let item = item_row(ctx, item_code)?;
        if text(&item, "default_item_manufacturer") == s(&self.manufacturer)
            && text(&item, "default_manufacturer_part_no") == s(&self.manufacturer_part_no)
            && !item.is_empty()
        {
            store::set_value(
                ctx.store,
                "Item",
                item_code,
                &[
                    ("default_item_manufacturer", Value::Null),
                    ("default_manufacturer_part_no", Value::Null),
                ],
            )?;
        }
        Ok(())
    }
}

impl Controller for ItemManufacturer {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let filters = [
            ("item_code", Value::from(s(&self.item_code))),
            ("manufacturer", Value::from(s(&self.manufacturer))),
        ];
        let duplicate = ctx.store.find(Self::DOCTYPE, &filters)?.iter().any(|r| {
            text(r, "name") != self.base.name
                && text(r, "manufacturer_part_no") == s(&self.manufacturer_part_no)
        });
        if duplicate {
            return throw(format!(
                "Duplicate entry against the item code {} and manufacturer {}",
                s(&self.item_code),
                s(&self.manufacturer)
            ));
        }
        if let Some(previous) = document::previous(ctx, &*self)? {
            let changed = !self.is_default
                || previous.item_code != self.item_code
                || previous.manufacturer != self.manufacturer
                || previous.manufacturer_part_no != self.manufacturer_part_no;
            if previous.is_default && changed {
                previous.clear_item_default(ctx)?;
            }
        }
        if self.is_default {
            set_where(
                ctx,
                Self::DOCTYPE,
                &[
                    ("item_code", Value::from(s(&self.item_code))),
                    ("is_default", Value::from(1)),
                ],
                &self.base.name,
                &[("is_default", Value::from(0))],
            )?;
            let item_code = s(&self.item_code);
            if !item_row(ctx, item_code)?.is_empty() {
                store::set_value(
                    ctx.store,
                    "Item",
                    item_code,
                    &[
                        ("default_item_manufacturer", Value::from(s(&self.manufacturer))),
                        (
                            "default_manufacturer_part_no",
                            Value::from(s(&self.manufacturer_part_no)),
                        ),
                    ],
                )?;
            }
        }
        Ok(())
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.is_default {
            self.clear_item_default(ctx)?;
        }
        Ok(())
    }
}

const STANDARD_STOCK_ENTRY_TYPES: &[&str] = &[
    "Material Issue",
    "Material Receipt",
    "Material Transfer",
    "Material Transfer for Manufacture",
    "Material Consumption for Manufacture",
    "Manufacture",
    "Repack",
    "Send to Subcontractor",
    "Disassemble",
    "Receive from Customer",
    "Return Raw Material to Customer",
    "Subcontracting Delivery",
    "Subcontracting Return",
];

impl Controller for StockEntryType {
    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        let name = self.base.name.as_str();
        if self.is_standard && !STANDARD_STOCK_ENTRY_TYPES.contains(&name) {
            return throw(format!("Stock Entry Type {name} cannot be set as standard"));
        }
        if self.is_standard && self.add_to_transit {
            return throw(format!(
                "Add to Transit cannot be enabled on the standard Stock Entry Type {name}. Create a separate Stock Entry Type for transit transfers."
            ));
        }
        if self.add_to_transit && s(&self.purpose) != "Material Transfer" {
            self.add_to_transit = false;
        }
        if self.batch_split && s(&self.purpose) != "Repack" {
            self.batch_split = false;
        }
        Ok(())
    }

    fn on_trash(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        if self.is_standard {
            return throw(format!(
                "Standard Stock Entry Type {} cannot be deleted",
                self.base.name
            ));
        }
        Ok(())
    }
}

impl Controller for WarehouseType {
    fn on_trash(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        if self.base.name == "Transit" {
            return throw("Warehouse Type Transit is required by the system and cannot be deleted");
        }
        Ok(())
    }
}

impl Controller for QualityInspectionTemplate {
    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        let mut seen: Vec<&str> = Vec::new();
        for (i, row) in self.item_quality_inspection_parameter.iter().enumerate() {
            let parameter = s(&row.specification);
            if seen.contains(&parameter) {
                return throw(format!(
                    "Row #{}: Parameter {parameter} is added more than once",
                    i + 1
                ));
            }
            seen.push(parameter);
        }
        for (i, row) in self.item_quality_inspection_parameter.iter().enumerate() {
            let (idx, parameter) = (i + 1, s(&row.specification));
            if row.formula_based_criteria {
                if s(&row.acceptance_formula).trim().is_empty() {
                    return throw(format!(
                        "Row #{idx}: Acceptance Criteria Formula is required for parameter {parameter}"
                    ));
                }
                continue;
            }
            if row.numeric && row.min_value > row.max_value {
                return throw(format!(
                    "Row #{idx}: Minimum Value cannot be greater than Maximum Value for parameter {parameter}"
                ));
            }
            if !row.numeric && set(&row.value).is_none() {
                return throw(format!(
                    "Row #{idx}: Acceptance Criteria Value is required for parameter {parameter}"
                ));
            }
        }
        Ok(())
    }
}

impl Controller for ShipmentParcelTemplate {
    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        for (label, value) in [
            ("Length (cm)", self.length),
            ("Width (cm)", self.width),
            ("Height (cm)", self.height),
            ("Weight (kg)", self.weight),
        ] {
            if value <= Decimal::ZERO {
                return throw(format!("{label} must be greater than 0"));
            }
        }
        Ok(())
    }
}

impl Controller for ItemAlternative {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let (Some(item_code), Some(other)) = (set(&self.item_code), set(&self.alternative_item_code)) else {
            return Ok(());
        };
        let item = item_row(ctx, item_code)?;
        let alternative = item_row(ctx, other)?;
        if !flag(&item, "allow_alternative_item") {
            return throw(format!("Cannot set alternative item for the item {item_code}"));
        }
        if item_code == other {
            return throw("Alternative item must not be same as item code");
        }
        // Perbedaan selain `is_stock_item` hanya peringatan di Python.
        if flag(&item, "is_stock_item") != flag(&alternative, "is_stock_item") {
            return throw(format!(
                "The value of Maintain Stock differs between Items {other} and {item_code}"
            ));
        }
        if self.two_way && !flag(&alternative, "allow_alternative_item") {
            return throw(format!("Allow Alternative Item must be checked on Item {other}"));
        }
        let filters = [
            ("item_code", Value::from(item_code)),
            ("alternative_item_code", Value::from(other)),
        ];
        if ctx
            .store
            .find(Self::DOCTYPE, &filters)?
            .iter()
            .any(|r| text(r, "name") != self.base.name)
        {
            return throw(format!("Record already exists for the item {item_code}"));
        }
        Ok(())
    }
}

const MANUFACTURING_INPUTS: fn(&ItemLeadTime) -> (i64, i64, i64, i64, Decimal) = |t| {
    (
        t.shift_time_in_hours,
        t.no_of_workstations,
        t.no_of_shift,
        t.manufacturing_time_in_mins,
        t.daily_yield,
    )
};

impl Controller for ItemLeadTime {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        // set_capacity_per_day
        self.total_workstation_time = self.shift_time_in_hours * self.no_of_workstations * self.no_of_shift;
        let computable = self.total_workstation_time != 0 && self.manufacturing_time_in_mins != 0;
        let changed = document::previous(ctx, &*self)?
            .is_some_and(|p| MANUFACTURING_INPUTS(&p) != MANUFACTURING_INPUTS(self));
        if computable || changed {
            let units = if computable {
                self.total_workstation_time as f64 / self.manufacturing_time_in_mins as f64 * 60.0
            } else {
                0.0
            };
            self.no_of_units_produced = units as i64;
            let capacity = self.daily_yield.to_f64().unwrap_or(0.0) * units / 100.0;
            self.capacity_per_day = capacity.ceil() as i64;
        }
        // validate_supplier_lead_times
        let mut suppliers: Vec<&str> = Vec::new();
        for (i, row) in self.supplier_lead_times.iter().enumerate() {
            let supplier = s(&row.supplier);
            if suppliers.contains(&supplier) {
                return throw(format!(
                    "Row #{}: Supplier {supplier} is already added in the Supplier Lead Times table",
                    i + 1
                ));
            }
            suppliers.push(supplier);
        }
        if self.supplier_lead_times.iter().filter(|r| r.is_default).count() > 1 {
            return throw("Only one supplier can be marked as default in the Supplier Lead Times table");
        }
        Ok(())
    }
}

impl Controller for CustomsTariffNumber {}
impl Controller for Manufacturer {}
impl Controller for QualityInspectionParameter {}
impl Controller for QualityInspectionParameterGroup {}
impl Controller for UomCategory {}
