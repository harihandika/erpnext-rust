//! STK-05-009 Quality Inspection: golden `parse_reading` dan rumus penerimaan, lalu alur dokumen.

use erp_stock::QualityInspection;
use erp_stock::quality_inspection::formula::{FormulaError, Operand, evaluate};
use erp_stock::quality_inspection::parse_reading;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, document, store, test_store};
use std::sync::{Mutex, PoisonError};

fn golden() -> Result<Value> {
    Ok(serde_json::from_str(include_str!(
        "golden/quality_inspection.json"
    ))?)
}

#[test]
fn parse_reading_matches_python() -> Result<()> {
    let golden = golden()?;
    let mut wrong = Vec::new();
    for case in golden["readings"].as_array().expect("daftar") {
        let text = |i: usize| case[i].as_str().unwrap_or("");
        let got = parse_reading(text(0), text(1), text(2));
        if got != case[3].as_f64() {
            wrong.push(format!("{case} -> {got:?}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{}: {:?}",
        wrong.len(),
        &wrong[..wrong.len().min(10)]
    );
    Ok(())
}

#[test]
fn formulas_match_python() -> Result<()> {
    let golden = golden()?;
    let mut wrong = Vec::new();
    for case in golden["formulas"].as_array().expect("daftar") {
        let data: Vec<(String, Operand)> = case[1]
            .as_object()
            .expect("data")
            .iter()
            .map(|(name, value)| {
                let value = match value {
                    Value::Null => Operand::None,
                    Value::String(s) => Operand::Str(s.clone()),
                    other => Operand::Float(other.as_f64().unwrap_or(0.0)),
                };
                (name.clone(), value)
            })
            .collect();
        let got = match evaluate(case[0].as_str().unwrap_or(""), &data) {
            Ok(value) => value.truthy().to_string(),
            Err(FormulaError::Name(name)) => format!("name:{name}"),
            Err(FormulaError::Invalid) => "error".to_string(),
        };
        if case[2].as_str() != Some(got.as_str()) {
            wrong.push(format!("{case} -> {got}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{}: {:#?}",
        wrong.len(),
        &wrong[..wrong.len().min(20)]
    );
    Ok(())
}

/// Tes dijalankan bergantian: skema PostgreSQL yang dibuat paralel menghabiskan lock server.
static SCHEMA: Mutex<()> = Mutex::new(());

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    erp_stock::register(&mut reg)?;
    Ok(reg)
}

fn row(v: Value) -> Result<Row> {
    Ok(serde_json::from_value(v)?)
}

fn fixtures(ctx: &mut Ctx<'_>) -> Result<()> {
    ctx.store.insert(
        "Item",
        row(
            json!({"name": "A", "item_code": "A", "is_stock_item": 1, "stock_uom": "Nos",
            "quality_inspection_template": "T1", "docstatus": 0}),
        )?,
    )?;
    let parameters = [
        json!({"specification": "Panjang", "numeric": 1, "min_value": 1, "max_value": 5}),
        json!({"specification": "Warna", "numeric": 0, "value": "OK"}),
        json!({"specification": "Rata", "numeric": 1, "formula_based_criteria": 1,
            "acceptance_formula": "mean < 3"}),
    ];
    for (i, mut parameter) in parameters.into_iter().enumerate() {
        let base = json!({"name": format!("p{i}"), "parent": "T1", "parenttype": "Quality Inspection Template",
            "parentfield": "item_quality_inspection_parameter", "idx": i + 1, "docstatus": 0});
        if let (Some(target), Value::Object(base)) = (parameter.as_object_mut(), base) {
            target.extend(base);
        }
        ctx.store
            .insert("Item Quality Inspection Parameter", row(parameter)?)?;
    }
    ctx.store.insert(
        "Stock Entry",
        row(json!({"name": "SE-1", "company": "_C", "purpose": "Material Receipt", "docstatus": 0}))?,
    )?;
    for (name, idx) in [("d1", 1), ("d2", 2)] {
        ctx.store.insert(
            "Stock Entry Detail",
            row(
                json!({"name": name, "parent": "SE-1", "parenttype": "Stock Entry", "parentfield": "items",
                "idx": idx, "item_code": "A", "docstatus": 0}),
            )?,
        )?;
    }
    Ok(())
}

fn inspection() -> Result<QualityInspection> {
    Ok(serde_json::from_value(
        json!({"naming_series": "MAT-QA-.YYYY.-", "report_date": "2026-12-23",
        "inspection_type": "Incoming", "reference_type": "Stock Entry", "reference_name": "SE-1",
        "item_code": "A", "inspected_by": "Administrator", "sample_size": 1}),
    )?)
}

fn link(ctx: &mut Ctx<'_>, detail: &str) -> Result<String> {
    let row = store::get(ctx.store, "Stock Entry Detail", detail)?.unwrap_or_default();
    Ok(row
        .get("quality_inspection")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string())
}

fn statuses(doc: &QualityInspection) -> Vec<&str> {
    doc.readings
        .iter()
        .map(|r| r.status.as_deref().unwrap_or(""))
        .collect()
}

#[test]
fn inspection_lifecycle() -> Result<()> {
    let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    fixtures(&mut ctx)?;

    let mut first = inspection()?;
    document::insert(&mut ctx, &mut first)?;
    assert_eq!(first.quality_inspection_template.as_deref(), Some("T1"));
    assert_eq!(statuses(&first), ["Rejected", "Rejected", "Accepted"]);
    assert_eq!(first.status.as_deref(), Some("Rejected"));
    assert_eq!(first.company.as_deref(), Some("_C"));
    assert_eq!(first.child_row_reference.as_deref(), Some("d1"));
    assert_eq!(link(&mut ctx, "d1")?, first.base.name);
    assert_eq!(link(&mut ctx, "d2")?, "");

    let mut doc: QualityInspection = document::get(&mut ctx, &first.base.name)?;
    doc.readings[0].reading_1 = Some("2,5".into());
    let error = document::save(&mut ctx, &mut doc).expect_err("format angka");
    assert!(
        error
            .to_string()
            .starts_with("Row #1: Reading 1 <strong>2,5</strong> is not a valid number"),
        "{error}"
    );
    let mut doc: QualityInspection = document::get(&mut ctx, &first.base.name)?;
    doc.readings[0].reading_1 = Some("2".into());
    doc.readings[1].reading_value = Some("OK".into());
    doc.readings[2].reading_1 = Some("1".into());
    doc.readings[2].reading_2 = Some("4".into());
    document::save(&mut ctx, &mut doc)?;
    assert_eq!(statuses(&doc), ["Accepted", "Accepted", "Accepted"]);
    assert_eq!(doc.status.as_deref(), Some("Accepted"));

    document::submit(&mut ctx, &mut doc)?;
    document::cancel(&mut ctx, &mut doc)?;
    assert_eq!(doc.status.as_deref(), Some("Cancelled"));
    assert_eq!(link(&mut ctx, "d1")?, "");

    // yang dibatalkan tidak lagi menempati baris
    let mut second = inspection()?;
    document::insert(&mut ctx, &mut second)?;
    assert_eq!(second.child_row_reference.as_deref(), Some("d1"));
    let mut third = inspection()?;
    document::insert(&mut ctx, &mut third)?;
    assert_eq!(third.child_row_reference.as_deref(), Some("d2"));
    let error = document::insert(&mut ctx, &mut inspection()?).expect_err("semua baris sudah diperiksa");
    assert!(
        error.to_string().contains("already has a Quality Inspection"),
        "{error}"
    );
    document::delete::<QualityInspection>(&mut ctx, &third.base.name)?;
    assert_eq!(link(&mut ctx, "d2")?, "");
    Ok(())
}

#[test]
fn inspection_requirements_and_formula_errors() -> Result<()> {
    let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    fixtures(&mut ctx)?;

    let mut receipt = inspection()?;
    receipt.reference_type = Some("Purchase Receipt".into());
    receipt.reference_name = Some("PR-1".into());
    let error = document::insert(&mut ctx, &mut receipt).expect_err("item tidak wajib inspeksi");
    assert!(
        error.to_string().contains("is disabled for the item A"),
        "{error}"
    );

    let mut doc = inspection()?;
    document::insert(&mut ctx, &mut doc)?;
    let mut doc: QualityInspection = document::get(&mut ctx, &doc.base.name)?;
    doc.readings[2].acceptance_formula = Some("abs(reading_1) < 1".into());
    let error = document::save(&mut ctx, &mut doc).expect_err("fungsi tidak dikenal");
    assert!(
        error
            .to_string()
            .starts_with("Row #3: <strong>'abs'</strong> is not a valid reading field."),
        "{error}"
    );
    let mut doc2: QualityInspection = document::get(&mut ctx, &doc.base.name)?;
    doc2.readings[2].acceptance_formula = Some("mean <".into());
    let error = document::save(&mut ctx, &mut doc2).expect_err("sintaks salah");
    assert_eq!(
        error.to_string(),
        "Row #3: Acceptance Criteria Formula is incorrect."
    );

    let mut empty = inspection()?;
    empty.sample_size = Default::default();
    document::insert(&mut ctx, &mut empty)?;
    let error = document::submit(&mut ctx, &mut empty).expect_err("tanpa sample");
    assert_eq!(error.to_string(), "Sample Size must be greater than zero");
    Ok(())
}
