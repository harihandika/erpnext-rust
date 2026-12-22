//! Asset Maintenance Team (AST-02-004). Pesan menyebut id user, bukan nama tampilannya.

use frappe_core::document::{self, Controller};
use frappe_core::meta::serde_json::Value;
use frappe_core::{Ctx, Error, Result};

use crate::AssetMaintenanceTeam;

fn members(team: &AssetMaintenanceTeam) -> Vec<&str> {
    team.maintenance_team_members
        .iter()
        .map(|r| r.team_member.as_deref().unwrap_or(""))
        .collect()
}

impl Controller for AssetMaintenanceTeam {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let now = members(self);
        for (i, member) in now.iter().enumerate() {
            if now[..i].contains(member) {
                return Err(Error::validation(format!(
                    "Row #{}: {member} is already a member of this team.",
                    i + 1
                )));
            }
        }
        let previous: Option<Self> = document::previous(ctx, &*self)?;
        let manager = self.maintenance_manager.as_deref().unwrap_or("");
        // tim lama dengan manajer di luar anggota tetap bisa disimpan sampai manajer atau keanggotaannya berubah
        let check = previous.as_ref().is_none_or(|p| {
            p.maintenance_manager.as_deref().unwrap_or("") != manager
                || (members(p).contains(&manager) && !now.contains(&manager))
        });
        if check && !manager.is_empty() && !now.contains(&manager) {
            return Err(Error::validation(format!(
                "Maintenance Manager {manager} must be a member of the team."
            )));
        }
        let Some(previous) = &previous else {
            return Ok(());
        };
        let removed: Vec<&str> = members(previous)
            .into_iter()
            .filter(|m| !now.contains(m))
            .collect();
        if removed.is_empty() {
            return Ok(());
        }
        let text = |row: &frappe_core::Row, key: &str| {
            row.get(key).and_then(Value::as_str).unwrap_or("").to_string()
        };
        let mut assignees: Vec<String> = Vec::new();
        let used = ctx.store.find(
            "Asset Maintenance",
            &[("maintenance_team", Value::from(self.base.name.as_str()))],
        )?;
        for maintenance in used {
            let tasks = ctx.store.find(
                "Asset Maintenance Task",
                &[
                    ("parent", Value::from(text(&maintenance, "name"))),
                    ("parenttype", Value::from("Asset Maintenance")),
                ],
            )?;
            for task in tasks {
                let user = text(&task, "assign_to");
                if removed.contains(&user.as_str())
                    && text(&task, "maintenance_status") != "Cancelled"
                    && !assignees.contains(&user)
                {
                    assignees.push(user);
                }
            }
        }
        if !assignees.is_empty() {
            return Err(Error::validation(format!(
                "Reassign the maintenance tasks of {} before removing them from the team.",
                assignees.join(", ")
            )));
        }
        Ok(())
    }
}
