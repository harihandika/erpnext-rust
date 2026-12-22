//! Operation dan Workstation Operating Component.

use erp_manufacturing::*;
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
    erp_accounts_core::register(&mut reg)?;
    erp_manufacturing::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    let op = |name: &str, subs: &[&str]| {
        json!({"name": name, "sub_operations": subs.iter()
            .map(|o| json!({"operation": o, "time_in_mins": 1.5})).collect::<Vec<_>>()})
    };
    let done: Operation = insert(&mut ctx, op("Rakit", &["Potong", "Las"]))?;
    assert_eq!(done.description.as_deref(), Some("Rakit"));
    assert_eq!(
        done.total_operation_time.to_string().parse::<f64>().ok(),
        Some(3.0)
    );
    assert!(error::<Operation>(&mut ctx, op("X", &["Las", "Las"])).contains("multiple times"));
    assert!(error::<Operation>(&mut ctx, op("Y", &["Y"])).contains("its own sub-operation"));

    ctx.store.insert(
        "Account",
        serde_json::from_value(
            json!({"name": "Pendapatan", "company": "_C", "root_type": "Income",
            "is_group": 0, "docstatus": 0, "lft": 0, "rgt": 0}),
        )?,
    )?;
    let component = |name: &str, rows: Value| json!({"component_name": name, "accounts": rows});
    assert!(
        error::<WorkstationOperatingComponent>(
            &mut ctx,
            component("Listrik", json!([{"company": "_C"}, {"company": "_C"}]))
        )
        .contains("already has an expense account")
    );
    assert!(
        error::<WorkstationOperatingComponent>(
            &mut ctx,
            component("Air", json!([{"company": "_C", "expense_account": "Pendapatan"}]))
        )
        .contains("must be an Expense ledger account")
    );
    Ok(())
}
