//! VAT Settings South Africa dan UAE.

use erp_regional::*;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Controller, Ctx, Registry, Result, builtin, document, test_store};

fn insert<T: Controller>(ctx: &mut Ctx<'_>, v: Value) -> Result<T> {
    let mut d: T = serde_json::from_value(v)?;
    document::insert(ctx, &mut d)?;
    Ok(d)
}

fn error<T: Controller>(ctx: &mut Ctx<'_>, v: Value) -> String {
    match insert::<T>(ctx, v) {
        Err(e) => e.to_string(),
        Ok(_) => String::from("tidak ada galat"),
    }
}

#[test]
fn master_rules() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_regional::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    for (name, country) in [("_A", "South Africa"), ("_B", "Indonesia")] {
        ctx.store.insert(
            "Company",
            serde_json::from_value(json!({"name": name, "country": country, "docstatus": 0,
            "lft": 0, "rgt": 0}))?,
        )?;
    }
    for (name, group) in [("VAT", 0), ("Induk", 1)] {
        ctx.store.insert(
            "Account",
            serde_json::from_value(json!({"name": name, "company": "_A", "is_group": group,
            "docstatus": 0, "lft": 0, "rgt": 0}))?,
        )?;
    }
    let settings = |company: &str, accounts: &[&str]| {
        json!({"company": company,
            "vat_accounts": accounts.iter().map(|a| json!({"account": a})).collect::<Vec<_>>()})
    };
    for (company, accounts, expected) in [
        ("_B", vec!["VAT"], "is not in South Africa"),
        ("_A", vec!["VAT", "VAT"], "added more than once"),
        ("_A", vec!["Induk"], "is a group account"),
        ("_A", vec!["Lain"], "does not belong to company _A"),
    ] {
        let got = error::<SouthAfricaVatSettings>(&mut ctx, settings(company, &accounts));
        assert!(got.contains(expected), "{got}");
    }
    let saved: SouthAfricaVatSettings = insert(&mut ctx, settings("_A", &["VAT"]))?;
    assert_eq!(saved.base.name, "_A");
    let uae = json!({"company": "_A", "uae_vat_accounts": [{"account": "VAT"}]});
    assert!(error::<UaeVatSettings>(&mut ctx, uae).contains("is not in United Arab Emirates"));
    Ok(())
}
