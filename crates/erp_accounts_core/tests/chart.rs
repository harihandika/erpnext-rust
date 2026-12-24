//! ACC-04-019: akun yang dibuat dari bagan standar sama dengan `create_charts` Python
//! (`tools/golden/chart_of_accounts.py`), dan pohonnya konsisten.

use erp_accounts_core::chart::{create_chart, standard_chart};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::num::{cint, flt};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, test_store};

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    Ok(reg)
}

fn text<'r>(row: &'r Value, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

#[test]
fn standard_charts_match_python() -> Result<()> {
    let golden: Value = serde_json::from_str(include_str!("golden/chart_of_accounts.json"))?;
    for template in ["Standard", "Standard with Numbers"] {
        let reg = registry()?;
        let mut store = test_store(&reg)?;
        let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
        let company: Row = serde_json::from_value(json!({"name": "_C", "company_name": "_C", "abbr": "C",
            "default_currency": "IDR", "docstatus": 0}))?;
        ctx.store.insert("Company", company)?;
        ctx.flags.ignore_links = true; // Currency tidak dibuat
        let created = create_chart(&mut ctx, "_C", &standard_chart(template)?)?;
        let expected = golden[template].as_array().expect("daftar akun");
        assert_eq!(created.len(), expected.len(), "{template}");
        let mut bounds = Vec::new();
        for (name, account) in created.iter().zip(expected) {
            assert_eq!(name, text(account, "name"), "{template}");
            let rows = ctx
                .store
                .find("Account", &[("name", Value::from(name.as_str()))])?;
            let row = Value::Object(rows[0].clone());
            for key in [
                "account_name",
                "parent_account",
                "root_type",
                "report_type",
                "account_number",
                "account_type",
                "account_category",
                "account_currency",
            ] {
                assert_eq!(text(&row, key), text(account, key), "{template} {name}.{key}");
            }
            assert_eq!(
                cint(&row["is_group"], 0),
                cint(&account["is_group"], 0),
                "{name}.is_group"
            );
            assert_eq!(
                flt(&row["tax_rate"]),
                flt(&account["tax_rate"]),
                "{name}.tax_rate"
            );
            bounds.push((
                cint(&row["lft"], 0),
                cint(&row["rgt"], 0),
                name.clone(),
                text(&row, "parent_account").to_string(),
            ));
        }
        // nested set: setiap anak berada di dalam rentang induknya, dan angka 1..2n dipakai tepat sekali
        let mut numbers: Vec<i64> = bounds.iter().flat_map(|b| [b.0, b.1]).collect();
        numbers.sort_unstable();
        assert_eq!(
            numbers,
            (1..=2 * bounds.len() as i64).collect::<Vec<_>>(),
            "{template}"
        );
        for (lft, rgt, name, parent) in &bounds {
            if let Some(p) = bounds.iter().find(|b| &b.2 == parent) {
                assert!(p.0 < *lft && *rgt < p.1, "{name}");
            }
        }
    }
    Ok(())
}

#[test]
fn disabling_a_dimension_locks_its_custom_fields() -> Result<()> {
    let mut reg = registry()?;
    reg.load_json(frappe_core::custom::DOCTYPE_JSON)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    for (name, options) in [
        ("Sales Invoice-cabang", "Branch"),
        ("Employee-cabang", "Department"),
    ] {
        let field: Row = serde_json::from_value(json!({"name": name, "dt": name.split('-').next(),
            "fieldname": "cabang", "options": options, "read_only": 0, "docstatus": 0}))?;
        ctx.store.insert("Custom Field", field)?;
    }
    let path = "erpnext.accounts.doctype.accounting_dimension.accounting_dimension.disable_dimension";
    let doc = json!({"doc": {"fieldname": "cabang", "document_type": "Branch", "disabled": 1}});
    frappe_core::method::execute(&mut ctx, path, "POST", serde_json::from_value(doc)?)?;
    let locked: Vec<i64> = ["Sales Invoice-cabang", "Employee-cabang"]
        .iter()
        .map(|name| {
            let rows = ctx.store.find("Custom Field", &[("name", Value::from(*name))])?;
            Ok(cint(&rows[0]["read_only"], 0))
        })
        .collect::<Result<_>>()?;
    assert_eq!(locked, [1, 0]);
    Ok(())
}
