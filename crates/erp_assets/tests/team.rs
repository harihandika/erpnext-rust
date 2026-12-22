//! Asset Maintenance Team.

use erp_assets::AssetMaintenanceTeam;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, document, test_store};

#[test]
fn member_rules() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_assets::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    let team = |name: &str, manager: &str, users: &[&str]| -> Result<AssetMaintenanceTeam> {
        let members: Vec<Value> = users
            .iter()
            .map(|u| json!({"team_member": u, "maintenance_role": "R"}))
            .collect();
        Ok(serde_json::from_value(
            json!({"maintenance_team_name": name, "maintenance_manager": manager,
            "company": "_C", "maintenance_team_members": members}),
        )?)
    };
    for (manager, users, expected) in [
        ("a", vec!["a", "a"], "already a member"),
        ("z", vec!["a"], "must be a member"),
    ] {
        let mut bad = team("X", manager, &users)?;
        let error = document::insert(&mut ctx, &mut bad).expect_err(expected);
        assert!(error.to_string().contains(expected), "{error}");
    }
    let mut good = team("T", "a", &["a", "b"])?;
    document::insert(&mut ctx, &mut good)?;
    for (doctype, row) in [
        (
            "Asset Maintenance",
            json!({"name": "M", "maintenance_team": "T", "docstatus": 0}),
        ),
        (
            "Asset Maintenance Task",
            json!({"name": "tk", "parent": "M", "parenttype": "Asset Maintenance", "assign_to": "b",
                "maintenance_status": "Planned", "docstatus": 0, "idx": 1}),
        ),
    ] {
        ctx.store.insert(doctype, serde_json::from_value(row)?)?;
    }
    good.maintenance_team_members
        .retain(|m| m.team_member.as_deref() == Some("a"));
    let error = document::save(&mut ctx, &mut good).expect_err("masih ditugaskan");
    assert!(
        error.to_string().contains("Reassign the maintenance tasks of b"),
        "{error}"
    );
    Ok(())
}
