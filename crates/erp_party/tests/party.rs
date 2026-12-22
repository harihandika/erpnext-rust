//! Customer dan Supplier: penamaan, grup, akun per company, limit kredit, pihak internal.

use erp_party::{Customer, Supplier};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, defaults, document, test_store};

fn insert<T: frappe_core::Controller>(ctx: &mut Ctx<'_>, v: Value) -> Result<T> {
    let mut d: T = serde_json::from_value(v)?;
    document::insert(ctx, &mut d)?;
    Ok(d)
}

fn message<T: std::fmt::Debug>(r: Result<T>) -> String {
    match r {
        Err(e) => e.to_string(),
        Ok(v) => panic!("expected error, got {v:?}"),
    }
}

#[test]
fn customer_and_supplier_rules() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_party::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    let row = |v: Value| -> Result<Row> { Ok(serde_json::from_value(v)?) };
    for (name, kind) in [("Piutang - C", "Receivable"), ("Hutang - C", "Payable")] {
        ctx.store.insert(
            "Account",
            row(
                json!({"name": name, "company": "_C", "account_type": kind, "is_group": 0, "disabled": 0,
                "docstatus": 0, "lft": 0, "rgt": 0}),
            )?,
        )?;
    }
    ctx.store.insert(
        "Customer Group",
        row(json!({"name": "Semua", "is_group": 1, "docstatus": 0, "lft": 1, "rgt": 2}))?,
    )?;
    ctx.flags.ignore_links = true;

    // bawaan: naming series
    let by_series: Customer = insert(
        &mut ctx,
        json!({"customer_name": "Budi", "customer_type": "Individual", "naming_series": "CUST-.YYYY.-"}),
    )?;
    assert!(
        by_series.base.name.starts_with("CUST-"),
        "{}",
        by_series.base.name
    );

    defaults::set_default(&mut ctx, "cust_master_name", Some("Customer Name"), "__default")?;
    let named = |extra: Value| {
        let mut v =
            json!({"customer_name": "Sari", "customer_type": "Individual", "naming_series": "CUST-.YYYY.-"});
        if let (Value::Object(v), Value::Object(extra)) = (&mut v, extra) {
            v.extend(extra);
        }
        v
    };
    let names: Vec<String> = (0..3)
        .map(|_| insert::<Customer>(&mut ctx, named(json!({}))).map(|c| c.base.name))
        .collect::<Result<_>>()?;
    assert_eq!(names, ["Sari", "Sari - 1", "Sari - 2"]);

    for (extra, expected) in [
        (
            json!({"customer_group": "Semua"}),
            "Cannot select a Group type Customer Group",
        ),
        (
            json!({"accounts": [{"company": "_C", "account": "Hutang - C"}]}),
            "Row 1: Account Hutang - C must be a Receivable account",
        ),
        (
            json!({"accounts": [{"company": "_C", "account": "Piutang - C"}, {"company": "_C"}]}),
            "There can only be 1 Account per Company",
        ),
        (
            json!({"credit_limits": [{"company": "_C", "credit_limit": 1}, {"company": "_C", "credit_limit": 2}]}),
            "Credit limit is already defined for the Company _C",
        ),
    ] {
        let got = message(insert::<Customer>(&mut ctx, named(extra)));
        assert!(got.starts_with(expected), "{got}");
    }
    let internal = json!({"is_internal_customer": 1, "represents_company": "_C"});
    insert::<Customer>(&mut ctx, named(internal.clone()))?;
    assert!(message(insert::<Customer>(&mut ctx, named(internal))).contains("already exists for _C"));

    defaults::set_default(&mut ctx, "supp_master_name", Some("Supplier Name"), "__default")?;
    let supplier: Supplier = insert(
        &mut ctx,
        json!({"supplier_name": "PT Sumber", "supplier_type": "Company",
            "accounts": [{"company": "_C", "account": "Hutang - C"}]}),
    )?;
    assert_eq!(supplier.base.name, "PT Sumber");
    Ok(())
}
