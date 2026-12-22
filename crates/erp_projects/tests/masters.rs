//! Project Type, Activity Cost, Project Template.

use erp_projects::*;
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
    erp_projects::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    let external: ProjectType = insert(&mut ctx, json!({"project_type": "External"}))?;
    let e = document::delete::<ProjectType>(&mut ctx, &external.base.name).expect_err("terkunci");
    assert!(e.to_string().contains("cannot delete Project Type"), "{e}");

    let cost = json!({"activity_type": "Rapat"});
    let first: ActivityCost = insert(&mut ctx, cost.clone())?;
    assert_eq!(first.title.as_deref(), Some("Rapat"));
    assert!(error::<ActivityCost>(&mut ctx, cost).starts_with("Default Activity Cost exists"));
    let own = json!({"activity_type": "Rapat", "employee": "E1", "employee_name": "Ani"});
    let second: ActivityCost = insert(&mut ctx, own.clone())?;
    assert_eq!(second.title.as_deref(), Some("Ani for Rapat"));
    assert!(error::<ActivityCost>(&mut ctx, own).starts_with("Activity Cost exists for Employee E1"));

    for (name, template, parent, duration) in [
        ("A", 1, "", 5),
        ("B", 1, "A", 3),
        ("C", 1, "A", 9),
        ("D", 0, "", 1),
    ] {
        ctx.store.insert(
            "Task",
            serde_json::from_value(json!({"name": name, "subject": name, "is_template": template,
                "parent_task": parent, "start": 0, "duration": duration, "docstatus": 0,
                "lft": 0, "rgt": 0}))?,
        )?;
    }
    let template = |tasks: &[&str]| {
        json!({"__newname": "T", "name": format!("T{}", tasks.concat()),
            "tasks": tasks.iter().map(|t| json!({"task": t})).collect::<Vec<_>>()})
    };
    insert::<ProjectTemplate>(&mut ctx, template(&["A", "B"]))?;
    assert!(error::<ProjectTemplate>(&mut ctx, template(&["D"])).contains("is not a Template Task"));
    assert!(error::<ProjectTemplate>(&mut ctx, template(&["A", "C"])).contains("ends after its parent"));
    Ok(())
}
