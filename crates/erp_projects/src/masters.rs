//! Controller master sederhana modul ini. Port langsung dari controller Python masing-masing.

use frappe_core::document::Controller;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde_json::Value;
use frappe_core::num::cint;
use frappe_core::store::Row;
use frappe_core::{Ctx, Error, Result};

use crate::{ActivityCost, ProjectTemplate, ProjectType};

fn s(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("")
}

impl Controller for ProjectType {
    fn on_trash(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        if self.base.name == "External" {
            return Err(Error::validation("You cannot delete Project Type 'External'"));
        }
        Ok(())
    }
}

impl Controller for ActivityCost {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let (employee, activity) = (s(&self.employee).to_string(), s(&self.activity_type).to_string());
        self.title = Some(if employee.is_empty() {
            activity.clone()
        } else {
            format!("{} for {activity}", s(&self.employee_name))
        });
        let duplicate = ctx
            .store
            .find(
                Self::DOCTYPE,
                &[("activity_type", Value::from(activity.as_str()))],
            )?
            .iter()
            .any(|r| text(r, "name") != self.base.name && text(r, "employee") == employee);
        if !duplicate {
            return Ok(());
        }
        Err(Error::validation_kind(
            "DuplicationError",
            if employee.is_empty() {
                format!("Default Activity Cost exists for Activity Type - {activity}")
            } else {
                format!("Activity Cost exists for Employee {employee} against Activity Type - {activity}")
            },
        ))
    }
}

impl Controller for ProjectTemplate {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let names: Vec<String> = self.tasks.iter().map(|r| s(&r.task).to_string()).collect();
        let tasks: Vec<Row> = ctx
            .store
            .find("Task", &[])?
            .into_iter()
            .filter(|t| names.iter().any(|n| n == text(t, "name")))
            .collect();
        let number = |t: &Row, key: &str| t.get(key).map_or(0, |v| cint(v, 0));
        let get = |name: &str| tasks.iter().find(|t| text(t, "name") == name);
        for (i, name) in names.iter().enumerate() {
            let idx = i + 1;
            let Some(task) = get(name) else {
                return Err(Error::validation(format!(
                    "Row {idx}: Task {name} does not exist"
                )));
            };
            if number(task, "is_template") == 0 {
                return Err(Error::validation(format!(
                    "Row {idx}: Task {name} is not a Template Task"
                )));
            }
            if let Some(parent) = get(text(task, "parent_task")) {
                let end = |t: &Row| number(t, "start") + number(t, "duration");
                if end(task) > end(parent) {
                    return Err(Error::validation(format!(
                        "Row {idx}: Task {name} ends after its parent task {}",
                        text(parent, "name")
                    )));
                }
            }
        }
        for name in &names {
            let mut depends = ctx.store.find(
                "Task Depends On",
                &[
                    ("parent", Value::from(name.as_str())),
                    ("parenttype", Value::from("Task")),
                ],
            )?;
            depends.sort_by_key(|r| number(r, "idx"));
            for row in &depends {
                let other = text(row, "task");
                if !names.iter().any(|n| n == other) {
                    return Err(Error::validation(format!(
                        "Task {name} depends on Task {other}. Please add Task {other} to the Tasks list."
                    )));
                }
            }
        }
        Ok(())
    }
}

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}
