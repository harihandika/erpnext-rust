//! Differential test `payment_schedule` terhadap kode Python asli ERPNext (TRX-04-001).
//!
//! `golden/payment_schedule.json` dibuat oleh `tools/golden/payment_schedule.py`: detail termin
//! (`get_payment_term_details`), jatuh tempo dari template (`get_due_date_from_template`), dan
//! `PaymentScheduleService.set_payment_schedule` + `validate_payment_schedule_amount` untuk invoice, order, dan
//! Quotation (template, jadwal manual, uang muka, write off, valuta asing, POS/opening).

use erp_transactions::payment_schedule::{
    get_due_date_from_template, get_payment_term_details, set_payment_schedule,
    validate_payment_schedule_amount,
};
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{self, Map, Value, json};
use frappe_core::num::Rounding;
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, test_store};

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    Ok(reg)
}

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, 23).unwrap_or_default()
}

fn day(v: &Value) -> Option<NaiveDate> {
    frappe_core::dates::getdate(v)
}

fn row(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

/// Nilai sama bila keduanya kosong (`None`/tidak ada/`""`), angka yang sama persis, atau JSON yang sama.
fn same(expected: Option<&Value>, actual: Option<&Value>) -> bool {
    let empty = |v: Option<&Value>| v.is_none_or(|v| v.is_null() || v.as_str() == Some(""));
    match (expected, actual) {
        _ if empty(expected) && empty(actual) => true,
        (Some(e), Some(a)) if e.is_number() && a.is_number() => e.as_f64() == a.as_f64(),
        (Some(e), Some(a)) => e == a,
        _ => false,
    }
}

fn diff(expected: &Value, actual: &Value) -> Vec<String> {
    let keys = |v: &Value| -> Vec<String> {
        v.as_object()
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default()
    };
    let mut all = keys(expected);
    all.extend(keys(actual));
    all.sort();
    all.dedup();
    all.into_iter()
        .filter(|k| !same(expected.get(k), actual.get(k)))
        .map(|k| format!("{k}: {:?} != {:?}", expected.get(&k), actual.get(&k)))
        .collect()
}

const TEXT_TERM_FIELDS: &[&str] = &[
    "description",
    "discount_type",
    "mode_of_payment",
    "due_date_based_on",
    "discount_validity_based_on",
    "payment_term",
];

fn insert_template(ctx: &mut Ctx<'_>, name: &str, terms: &[Value], allocate: i64) -> Result<()> {
    ctx.store.insert(
        "Payment Terms Template",
        row(json!({"name": name, "template_name": name, "docstatus": 0,
            "allocate_payment_based_on_payment_terms": allocate})),
    )?;
    for (i, term) in terms.iter().enumerate() {
        let mut detail: Map<String, Value> = term
            .as_object()
            .into_iter()
            .flatten()
            // kolom teks tetap diisi null agar default kolom PostgreSQL tidak menggantikannya
            .filter(|(k, v)| !v.is_null() || TEXT_TERM_FIELDS.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        detail.extend(row(json!({"name": format!("{name}-{i}"), "parent": name,
            "parenttype": "Payment Terms Template", "parentfield": "terms", "idx": i + 1, "docstatus": 0})));
        ctx.store.insert("Payment Terms Template Detail", detail)?;
    }
    Ok(())
}

fn check(ctx: &mut Ctx<'_>, case: &Value) -> Result<Vec<String>> {
    ctx.numbers.currency_precision = case["precision"].as_u64().and_then(|p| u32::try_from(p).ok());
    ctx.numbers.rounding =
        Rounding::from_setting(case["rounding"].as_str().unwrap_or("")).unwrap_or_default();
    match case["kind"].as_str().unwrap_or("") {
        "term" => {
            let got = get_payment_term_details(
                &case["term"],
                day(&case["posting_date"]),
                case["grand_total"].as_f64().unwrap_or(0.0),
                case["base_grand_total"].as_f64().unwrap_or(0.0),
                day(&case["bill_date"]),
                today(),
            );
            Ok(diff(&case["result"], &Value::Object(got)))
        }
        "template_due" => {
            let name = case["template"].as_str().unwrap_or("");
            insert_template(
                ctx,
                name,
                case["terms"].as_array().map_or(&[][..], Vec::as_slice),
                0,
            )?;
            let posting = day(&case["posting_date"]).unwrap_or_default();
            let got = get_due_date_from_template(ctx, name, posting, day(&case["bill_date"]))?;
            let expected = case["result"].as_str().unwrap_or("");
            Ok((frappe_core::dates::iso(got) != expected)
                .then(|| format!("due {got} != {expected}"))
                .into_iter()
                .collect())
        }
        _ => {
            if let Some(name) = case["template"].as_str() {
                let terms = case["terms"].as_array().map_or(&[][..], Vec::as_slice);
                insert_template(ctx, name, terms, case["allocate"].as_i64().unwrap_or(0))?;
            }
            let doctype = case["doctype"].as_str().unwrap_or("");
            let mut doc = case["doc"].clone();
            let outcome = set_payment_schedule(ctx, doctype, &mut doc, false)
                .and_then(|()| validate_payment_schedule_amount(ctx, doctype, &doc));
            let mut problems = Vec::new();
            let error = outcome.err().map(|e| e.to_string());
            if error.as_deref() != case["error"].as_str() {
                problems.push(format!("error {error:?} != {:?}", case["error"]));
            }
            if !same(
                Some(&case["payment_terms_template"]),
                doc.get("payment_terms_template"),
            ) {
                problems.push(format!(
                    "template {:?} != {:?}",
                    case["payment_terms_template"],
                    doc.get("payment_terms_template")
                ));
            }
            let expected = case["result"].as_array().map_or(&[][..], Vec::as_slice);
            let actual = doc["payment_schedule"].as_array().map_or(&[][..], Vec::as_slice);
            if expected.len() != actual.len() {
                problems.push(format!("rows {} != {}", expected.len(), actual.len()));
            }
            for (i, (e, a)) in expected.iter().zip(actual).enumerate() {
                problems.extend(diff(e, a).into_iter().map(|d| format!("row {i}: {d}")));
            }
            Ok(problems)
        }
    }
}

#[test]
fn payment_schedule_matches_python() -> Result<()> {
    let cases: Vec<Value> = serde_json::from_str(include_str!("golden/payment_schedule.json"))?;
    assert!(cases.len() >= 500);
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = || today().and_hms_opt(8, 0, 0).unwrap_or_default();
    ctx.store.insert(
        "Company",
        row(
            json!({"name": "Co", "company_name": "Co", "abbr": "C", "default_currency": "IDR",
            "docstatus": 0}),
        ),
    )?;
    let mut failures = Vec::new();
    for (i, case) in cases.iter().enumerate() {
        let problems = check(&mut ctx, case)?;
        if !problems.is_empty() {
            failures.push(format!("case {i} ({}): {problems:?}", case["kind"]));
        }
    }
    assert!(
        failures.is_empty(),
        "{} gagal: {:#?}",
        failures.len(),
        &failures[..failures.len().min(8)]
    );
    Ok(())
}
