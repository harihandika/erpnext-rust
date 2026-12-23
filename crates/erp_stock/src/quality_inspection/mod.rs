//! Quality Inspection (STK-05-009). Port `stock/doctype/quality_inspection/quality_inspection.py`.
//!
//! Status tiap bacaan dari nilai penerimaan, rentang angka, atau rumus ([`formula`]); submit mewajibkan sample
//! size dan status; nama dokumen ditulis ke baris voucher acuan (atau Job Card) dan dilepas saat dibatalkan atau
//! dihapus.
//!
//! Belum: `on_discard`, query pencarian (`item_query`, `quality_inspection_query`), `make_quality_inspection` dari
//! BOM, dan kewajiban inspeksi pada transaksi stok (milik `stock_controller`).

pub mod formula;

use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::rust_decimal::prelude::ToPrimitive;
use frappe_core::meta::serde_json::Value;
use frappe_core::num::cint;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Perm, Result, defaults, permissions, single};

use self::formula::{FormulaError, Operand, evaluate, python_float};
use crate::common::{flag, row_of, s, set, text, throw};
use crate::{QualityInspection, QualityInspectionReading};

fn bold(text: &str) -> String {
    format!("<strong>{text}</strong>")
}

/// `NUMBER_FORMAT_MAP` Frappe: (format, pemisah desimal, pemisah ribuan).
const NUMBER_FORMATS: &[(&str, &str, &str)] = &[
    ("#,###.##", ".", ","),
    ("#.###,##", ",", "."),
    ("# ###.##", ".", " "),
    ("# ###,##", ",", " "),
    ("#'###.##", ".", "'"),
    ("#, ###.##", ".", ", "),
    ("#,##,###.##", ".", ","),
    ("#,###.###", ".", ","),
    ("#.###", "", "."),
    ("#,###", "", ","),
    ("#.########", ".", ""),
];

/// Pemisah angka bacaan menurut `number_format` user (`get_reading_separators`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Separators {
    /// Format asalnya.
    pub number_format: &'static str,
    /// Pemisah desimal.
    pub decimal: &'static str,
    /// Pemisah ribuan; kosong = tidak dipakai.
    pub comma: &'static str,
}

/// `get_reading_separators`: format tanpa pemisah desimal tetap menerima titik.
pub fn separators(number_format: &str) -> Separators {
    let &(number_format, decimal, comma) = NUMBER_FORMATS
        .iter()
        .find(|(f, _, _)| *f == number_format)
        .unwrap_or(&NUMBER_FORMATS[0]);
    let decimal = if decimal.is_empty() { "." } else { decimal };
    Separators {
        number_format,
        decimal,
        comma: if comma == decimal { "" } else { comma },
    }
}

/// `parse_reading`: bacaan sebagai angka, atau `None` bila bukan angka dalam format itu.
pub fn parse_reading(value: &str, decimal: &str, comma: &str) -> Option<f64> {
    let mut value = value.trim().to_string();
    let integer_part = value.split(decimal).next().unwrap_or("").to_string();
    if !comma.is_empty() && integer_part.contains(comma) {
        let groups: Vec<&str> = integer_part.split(comma).collect();
        let first = groups.first().copied().unwrap_or("");
        let lead = first.strip_prefix(['+', '-']).unwrap_or(first);
        let last = groups.last().copied().unwrap_or("");
        let length = |g: &str| g.chars().count();
        if !(1..=3).contains(&length(lead)) || length(last) != 3 {
            return None;
        }
        if groups[1..groups.len() - 1]
            .iter()
            .any(|g| !matches!(length(g), 2 | 3))
        {
            return None;
        }
        value = value.replace(comma, "");
    }
    if decimal != "." {
        value = value.replace(decimal, ".");
    }
    python_float(&value).filter(|n| n.is_finite())
}

fn user_separators(ctx: &mut Ctx<'_>) -> Result<Separators> {
    let user = ctx.user.clone();
    let format = match defaults::get_default(ctx, "number_format", &user)? {
        Some(format) => Some(format),
        None => defaults::get_default(ctx, "number_format", "__default")?,
    };
    Ok(separators(format.as_deref().unwrap_or("")))
}

/// `reading_1` sampai `reading_10`.
fn readings(row: &QualityInspectionReading) -> [Option<&str>; 10] {
    [
        &row.reading_1,
        &row.reading_2,
        &row.reading_3,
        &row.reading_4,
        &row.reading_5,
        &row.reading_6,
        &row.reading_7,
        &row.reading_8,
        &row.reading_9,
        &row.reading_10,
    ]
    .map(Option::as_deref)
}

fn filled(value: Option<&str>) -> Option<&str> {
    value.filter(|v| !v.trim().is_empty())
}

fn parsed(value: &str, sep: &Separators) -> f64 {
    parse_reading(value, sep.decimal, sep.comma).unwrap_or(0.0)
}

/// `min_max_criteria_passed`: semua bacaan terisi ada dalam rentang (tanpa bacaan = gagal).
fn min_max_passed(row: &QualityInspectionReading, sep: &Separators) -> bool {
    let number = |v: Decimal| v.to_f64().unwrap_or(0.0);
    let (min, max) = (number(row.min_value), number(row.max_value));
    let mut any = false;
    for value in readings(row).into_iter().filter_map(filled) {
        any = true;
        let value = parsed(value, sep);
        if !(min <= value && value <= max) {
            return false;
        }
    }
    any
}

/// `get_formula_evaluation_data`.
fn formula_data(row: &QualityInspectionReading, sep: &Separators) -> Vec<(String, Operand)> {
    if !row.numeric {
        let value = row.reading_value.clone().map_or(Operand::None, Operand::Str);
        return vec![("reading_value".to_string(), value)];
    }
    let mut data: Vec<(String, Operand)> = readings(row)
        .into_iter()
        .enumerate()
        .map(|(i, v)| {
            let number = v.map_or(0.0, |v| parsed(v, sep));
            (format!("reading_{}", i + 1), Operand::Float(number))
        })
        .collect();
    let values: Vec<f64> = readings(row)
        .into_iter()
        .filter_map(filled)
        .map(|v| parsed(v, sep))
        .collect();
    let mean = if values.is_empty() {
        0.0
    } else {
        values.iter().sum::<f64>() / values.len() as f64
    };
    data.push(("mean".to_string(), Operand::Float(mean)));
    data
}

/// Status satu bacaan menurut rumus atau nilai penerimaan.
fn reading_passed(row: &QualityInspectionReading, idx: usize, sep: &Separators) -> Result<bool> {
    if !row.formula_based_criteria {
        return Ok(if row.numeric {
            min_max_passed(row, sep)
        } else {
            s(&row.reading_value) == s(&row.value)
        });
    }
    let Some(formula) = set(&row.acceptance_formula) else {
        return throw(format!("Row #{idx}: Acceptance Criteria Formula is required."));
    };
    match evaluate(formula, &formula_data(row, sep)) {
        Ok(value) => Ok(value.truthy()),
        Err(FormulaError::Name(name)) => throw(format!(
            "Row #{idx}: {} is not a valid reading field. Please refer to the field description.",
            bold(&format!("'{name}'"))
        )),
        Err(FormulaError::Invalid) => throw(format!("Row #{idx}: Acceptance Criteria Formula is incorrect.")),
    }
}

/// Baris `Item Quality Inspection Parameter` sebuah template, urut `idx` (`get_template_details`).
fn template_details(ctx: &mut Ctx<'_>, template: &str) -> Result<Vec<Row>> {
    let filters = [
        ("parent", Value::from(template)),
        ("parenttype", Value::from("Quality Inspection Template")),
    ];
    let mut rows = ctx.store.find("Item Quality Inspection Parameter", &filters)?;
    rows.sort_by_key(|r| r.get("idx").map_or(0, |v| cint(v, 0)));
    Ok(rows)
}

fn apply_criteria(reading: &mut QualityInspectionReading, criteria: &Row) {
    let optional = |key: &str| Some(text(criteria, key).to_string()).filter(|v| !v.is_empty());
    let number = |key: &str| criteria.get(key).map_or(Decimal::ZERO, frappe_core::num::flt);
    reading.specification = optional("specification");
    reading.value = optional("value");
    reading.acceptance_formula = optional("acceptance_formula");
    reading.numeric = flag(criteria, "numeric");
    reading.formula_based_criteria = flag(criteria, "formula_based_criteria");
    reading.min_value = number("min_value");
    reading.max_value = number("max_value");
}

fn setting(ctx: &mut Ctx<'_>, field: &str) -> Result<Value> {
    single::get_value(ctx, "Stock Settings", field)
}

/// Nama DocType baris voucher acuan.
fn child_doctype(reference_type: &str) -> String {
    if reference_type == "Stock Entry" {
        "Stock Entry Detail".to_string()
    } else {
        format!("{reference_type} Item")
    }
}

fn has_field(ctx: &Ctx<'_>, doctype: &str, field: &str) -> bool {
    ctx.registry.get(doctype).is_ok_and(|m| m.field(field).is_some())
}

/// Bundle yang memuat batch `batch_no`.
fn batch_bundles(ctx: &mut Ctx<'_>, batch_no: &str) -> Result<Vec<String>> {
    if !ctx.registry.has("Serial and Batch Entry") {
        return Ok(Vec::new());
    }
    Ok(ctx
        .store
        .find("Serial and Batch Entry", &[("batch_no", Value::from(batch_no))])?
        .iter()
        .map(|r| text(r, "parent").to_string())
        .collect())
}

/// `get_row_batch_conditions`: (baris memuat batch ini, baris tanpa batch sama sekali).
fn batch_match(row: &Row, batch_no: &str, bundles: &[String], has_rejected: bool) -> (bool, bool) {
    let row_batch = text(row, "batch_no");
    let bundle = text(row, "serial_and_batch_bundle");
    let in_batch = |name: &str| bundles.iter().any(|b| b == name);
    let mut has_batch = row_batch == batch_no || in_batch(bundle);
    let mut has_no_batch = row_batch.is_empty() && bundle.is_empty();
    if has_rejected {
        let rejected = text(row, "rejected_serial_and_batch_bundle");
        let qty = row.get("qty").map_or(Decimal::ZERO, frappe_core::num::flt);
        // baris yang ditolak seluruhnya hanya menyimpan batch di bundle tolakan
        let fully_rejected = has_no_batch && qty.is_zero() && !rejected.is_empty();
        has_batch |= fully_rejected && in_batch(rejected);
        has_no_batch &= !fully_rejected;
    }
    (has_batch, has_no_batch)
}

impl QualityInspection {
    /// (jenis, nama) voucher acuan.
    fn reference(&self) -> Option<(&str, &str)> {
        set(&self.reference_type).zip(set(&self.reference_name))
    }

    fn check_reference_permission(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some((doctype, name)) = self.reference() else {
            return Ok(());
        };
        if ctx.flags.ignore_permissions || !ctx.registry.has(doctype) {
            return Ok(());
        }
        let previous = document::previous(ctx, self)?;
        if previous.is_some_and(|p| p.reference() == self.reference()) {
            return Ok(());
        }
        let Some(row) = store::get(ctx.store, doctype, name)? else {
            return Ok(());
        };
        if !permissions::has_permission(ctx, doctype, Perm::Read, Some(&row))? {
            return Err(Error::PermissionDenied(format!(
                "No permission for {doctype} {name}"
            )));
        }
        Ok(())
    }

    fn item_template(&self, ctx: &mut Ctx<'_>) -> Result<Option<String>> {
        let item = row_of(ctx, "Item", s(&self.item_code))?;
        Ok(Some(text(&item, "quality_inspection_template").to_string()).filter(|t| !t.is_empty()))
    }

    /// `get_item_specification_details`: isi bacaan dari template Item.
    pub fn fill_readings(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if set(&self.quality_inspection_template).is_none() {
            self.quality_inspection_template = self.item_template(ctx)?;
        }
        let Some(template) = set(&self.quality_inspection_template).map(str::to_string) else {
            return Ok(());
        };
        self.readings.clear();
        for criteria in template_details(ctx, &template)? {
            let mut reading = QualityInspectionReading::default();
            apply_criteria(&mut reading, &criteria);
            reading.status = Some("Accepted".into());
            let parameter = row_of(ctx, "Quality Inspection Parameter", s(&reading.specification))?;
            reading.parameter_group =
                Some(text(&parameter, "parameter_group").to_string()).filter(|g| !g.is_empty());
            self.readings.push(reading);
        }
        Ok(())
    }

    fn acceptance_criteria_from_template(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let template = match set(&self.quality_inspection_template) {
            Some(template) => Some(template.to_string()),
            None => self.item_template(ctx)?,
        };
        let Some(template) = template else {
            return Ok(());
        };
        let parameters = template_details(ctx, &template)?;
        for reading in &mut self.readings {
            let name = s(&reading.specification).to_string();
            if let Some(criteria) = parameters.iter().rfind(|p| text(p, "specification") == name) {
                apply_criteria(reading, criteria);
            }
        }
        Ok(())
    }

    /// `validate_reading_number_format`: bacaan baru yang bukan angka ditolak; yang sudah tersimpan dibiarkan.
    fn check_number_format(&self, ctx: &mut Ctx<'_>, sep: &Separators) -> Result<()> {
        let previous = document::previous(ctx, self)?;
        for (idx, row) in self.readings.iter().enumerate() {
            if !row.numeric || row.manual_inspection {
                continue;
            }
            let stored = previous
                .as_ref()
                .and_then(|p| p.readings.iter().find(|r| r.base.name == row.base.name));
            for (i, value) in readings(row).into_iter().enumerate() {
                let Some(value) = filled(value) else {
                    continue;
                };
                if stored.is_some_and(|s| readings(s)[i] == Some(value)) {
                    continue;
                }
                if parse_reading(value, sep.decimal, sep.comma).is_none() {
                    return throw(format!(
                        "Row #{}: Reading {} {} is not a valid number in the {} number format. Use {} as the decimal separator.",
                        idx + 1,
                        i + 1,
                        bold(value),
                        bold(sep.number_format),
                        bold(sep.decimal)
                    ));
                }
            }
        }
        Ok(())
    }

    fn inspect(&mut self, sep: &Separators) -> Result<()> {
        for (i, row) in self.readings.iter_mut().enumerate() {
            if row.manual_inspection {
                continue;
            }
            let passed = reading_passed(row, i + 1, sep)?;
            row.status = Some(if passed { "Accepted" } else { "Rejected" }.into());
        }
        if !self.manual_inspection {
            let rejected = self.readings.iter().any(|r| s(&r.status) == "Rejected");
            self.status = Some(if rejected { "Rejected" } else { "Accepted" }.into());
        }
        Ok(())
    }

    fn check_inspection_required(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        if cint(
            &setting(ctx, "allow_to_make_quality_inspection_after_purchase_or_delivery")?,
            0,
        ) != 0
        {
            return Ok(());
        }
        let (field, label) = match s(&self.reference_type) {
            "Purchase Receipt" | "Purchase Invoice" => ("inspection_required_before_purchase", "Purchase"),
            "Delivery Note" | "Sales Invoice" => ("inspection_required_before_delivery", "Delivery"),
            _ => return Ok(()),
        };
        let item = s(&self.item_code);
        if !flag(&row_of(ctx, "Item", item)?, field) {
            return throw(format!(
                "'Inspection Required before {label}' is disabled for the item {item}, no need to create the QI"
            ));
        }
        Ok(())
    }

    /// `set_child_row_reference`: baris voucher pertama untuk item ini yang belum punya inspeksi.
    fn set_child_row_reference(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if set(&self.child_row_reference).is_some() {
            return Ok(());
        }
        let Some((reference_type, reference_name)) = self.reference() else {
            return Ok(());
        };
        let (reference_type, reference_name) = (reference_type.to_string(), reference_name.to_string());
        let child = child_doctype(&reference_type);
        if !ctx.registry.has(&child) {
            return Ok(());
        }
        let item_code = s(&self.item_code).to_string();
        let taken: Vec<String> = ctx
            .store
            .find(QualityInspection::DOCTYPE, &[])?
            .iter()
            .filter(|q| q.get("docstatus").map_or(0, |v| cint(v, 0)) < 2 && text(q, "name") != self.base.name)
            .map(|q| text(q, "child_row_reference").to_string())
            .collect();
        let parent = [("parent", Value::from(reference_name.as_str()))];
        let all = ctx.store.find(&child, &parent)?;
        let mut rows: Vec<&Row> = all
            .iter()
            .filter(|r| {
                text(r, "item_code") == item_code
                    && r.get("docstatus").map_or(0, |v| cint(v, 0)) < 2
                    && !taken.iter().any(|t| t == text(r, "name"))
            })
            .collect();
        rows.sort_by_key(|r| r.get("idx").map_or(0, |v| cint(v, 0)));
        if let Some(batch_no) = set(&self.batch_no) {
            if has_field(ctx, &child, "batch_no") {
                let bundles = batch_bundles(ctx, batch_no)?;
                let rejected = has_field(ctx, &child, "rejected_serial_and_batch_bundle");
                rows.retain(|r| {
                    let (with, without) = batch_match(r, batch_no, &bundles, rejected);
                    with || without
                });
                // baris berbatch ini didahulukan (urutan `idx` dipertahankan)
                rows.sort_by_key(|r| !batch_match(r, batch_no, &bundles, rejected).0);
            }
        }
        if let Some(row) = rows.first() {
            self.child_row_reference = Some(text(row, "name").to_string());
        } else if has_field(ctx, &child, "quality_inspection")
            && all.iter().any(|r| {
                let inspection = text(r, "quality_inspection");
                text(r, "item_code") == item_code && !inspection.is_empty() && inspection != self.base.name
            })
        {
            return throw(format!(
                "Every row of Item {} in {reference_type} {} already has a Quality Inspection",
                bold(&item_code),
                bold(&reference_name)
            ));
        }
        Ok(())
    }

    fn set_company(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some((doctype, name)) = self.reference() else {
            return Ok(());
        };
        if !ctx.registry.has(doctype) {
            return Ok(());
        }
        let company = store::get(ctx.store, doctype, name)?
            .map(|r| text(&r, "company").to_string())
            .filter(|c| !c.is_empty());
        if company != self.company {
            self.company = company;
        }
        Ok(())
    }

    /// `update_qc_reference`: tulis (atau lepas) nama inspeksi di baris voucher atau Job Card.
    fn update_reference(&self, ctx: &mut Ctx<'_>, remove: bool) -> Result<()> {
        let Some((reference_type, reference_name)) = self.reference() else {
            return Ok(());
        };
        if !ctx.registry.has(reference_type) {
            return Ok(());
        }
        let docstatus = self.base.docstatus as i64;
        let release = docstatus == 2 || remove;
        let link = Value::from(if release { "" } else { self.base.name.as_str() });
        let modified = store::get(ctx.store, QualityInspection::DOCTYPE, &self.base.name)?
            .and_then(|r| r.get("modified").cloned())
            .unwrap_or(Value::Null);
        if reference_type == "Job Card" {
            let card = row_of(ctx, reference_type, reference_name)?;
            let produced = Some(text(&card, "finished_good"))
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| text(&card, "production_item"));
            if s(&self.item_code) == produced {
                store::set_value(
                    ctx.store,
                    reference_type,
                    reference_name,
                    &[("quality_inspection", link), ("modified", modified)],
                )?;
            }
            return Ok(());
        }
        let child = child_doctype(reference_type);
        if !has_field(ctx, &child, "quality_inspection") {
            return Ok(());
        }
        let batch = match set(&self.batch_no) {
            Some(batch_no) if docstatus < 2 => {
                let bundles = batch_bundles(ctx, batch_no)?;
                Some((batch_no, bundles))
            }
            _ => None,
        };
        let rejected = has_field(ctx, &child, "rejected_serial_and_batch_bundle");
        let parent = [("parent", Value::from(reference_name))];
        for row in ctx.store.find(&child, &parent)? {
            if text(&row, "item_code") != s(&self.item_code) {
                continue;
            }
            if let Some((batch_no, bundles)) = &batch {
                let matches = if set(&self.child_row_reference).is_some() {
                    let (with, without) = batch_match(&row, batch_no, bundles, rejected);
                    with || without
                } else {
                    text(&row, "batch_no") == *batch_no
                };
                if !matches {
                    continue;
                }
            }
            let current = text(&row, "quality_inspection");
            let ours = if release {
                current == self.base.name
            } else {
                current.is_empty() || current == self.base.name
            };
            if !ours || set(&self.child_row_reference).is_some_and(|c| c != text(&row, "name")) {
                continue;
            }
            store::set_value(
                ctx.store,
                &child,
                text(&row, "name"),
                &[("quality_inspection", link.clone())],
            )?;
        }
        if store::get(ctx.store, reference_type, reference_name)?.is_some() {
            store::set_value(
                ctx.store,
                reference_type,
                reference_name,
                &[("modified", modified)],
            )?;
        }
        Ok(())
    }

    /// `action_if_quality_inspection_is_not_submitted`: "" / Warn menulis saat simpan, Stop saat submit.
    fn action_if_draft(ctx: &mut Ctx<'_>) -> Result<String> {
        Ok(setting(ctx, "action_if_quality_inspection_is_not_submitted")?
            .as_str()
            .unwrap_or("")
            .to_string())
    }

    fn linked_on_reference(&self, ctx: &mut Ctx<'_>, reference_type: &str, name: &str) -> Result<bool> {
        if reference_type == "Job Card" {
            let card = row_of(ctx, reference_type, name)?;
            return Ok(text(&card, "quality_inspection") == self.base.name);
        }
        let child = child_doctype(reference_type);
        if !has_field(ctx, &child, "quality_inspection") {
            return Ok(false);
        }
        let filters = [
            ("parent", Value::from(name)),
            ("quality_inspection", Value::from(self.base.name.as_str())),
        ];
        Ok(!ctx.store.find(&child, &filters)?.is_empty())
    }
}

impl Controller for QualityInspection {
    fn ignore_linked_doctypes(&self) -> &[&str] {
        &["Serial and Batch Bundle"]
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.check_reference_permission(ctx)?;
        if self.readings.is_empty() && set(&self.item_code).is_some() {
            self.fill_readings(ctx)?;
        }
        if s(&self.inspection_type) == "In Process" && s(&self.reference_type) == "Job Card" {
            self.acceptance_criteria_from_template(ctx)?;
        }
        if !self.readings.is_empty() {
            let sep = user_separators(ctx)?;
            self.check_number_format(ctx, &sep)?;
            self.inspect(&sep)?;
        }
        self.check_inspection_required(ctx)?;
        if s(&self.status) == "Cancelled" && (self.base.docstatus as i64) < 2 {
            return throw("Status Cancelled can only be set by cancelling the Quality Inspection");
        }
        self.set_child_row_reference(ctx)?;
        self.set_company(ctx)
    }

    fn before_submit(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        if self.sample_size <= Decimal::ZERO {
            return throw("Sample Size must be greater than zero");
        }
        for (i, reading) in self.readings.iter().enumerate() {
            if set(&reading.status).is_none() {
                return throw(format!("Row #{}: Status is mandatory", i + 1));
            }
        }
        Ok(())
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if matches!(Self::action_if_draft(ctx)?.as_str(), "" | "Warn") {
            self.update_reference(ctx, false)?;
        }
        Ok(())
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if Self::action_if_draft(ctx)? == "Stop" {
            self.update_reference(ctx, false)?;
        }
        Ok(())
    }

    fn before_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some((reference_type, name)) = self.reference() else {
            return Ok(());
        };
        let allowed = setting(ctx, "allow_to_make_quality_inspection_after_purchase_or_delivery")?;
        if cint(&allowed, 0) != 0 || !ctx.registry.has(reference_type) {
            return Ok(());
        }
        let submitted = store::get(ctx.store, reference_type, name)?
            .is_some_and(|d| d.get("docstatus").map_or(0, |v| cint(v, 0)) == 1);
        if submitted && self.linked_on_reference(ctx, reference_type, name)? {
            return throw(format!(
                "Quality Inspection {} is used by {reference_type} {name}. Cancel {name} first.",
                bold(&self.base.name)
            ));
        }
        Ok(())
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.update_reference(ctx, false)?;
        self.status = Some("Cancelled".into());
        store::set_value(
            ctx.store,
            QualityInspection::DOCTYPE,
            &self.base.name,
            &[("status", Value::from("Cancelled"))],
        )
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.update_reference(ctx, true)
    }
}
