//! Fungsi whitelist Projects untuk `/api/method` (PRJ-09): `project.py`, `task.py`, `timesheet.py`,
//! `projects/utils.py`, tab Overview, dan tab Costing.
//!
//! Method pencarian (`search link`) mengembalikan baris berupa list seperti `.run()` Python. Belum:
//! `create_kanban_board_if_not_exists` (Kanban Board belum ada di inti).

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::method::Method;
use frappe_core::num::{cint, flt};
use frappe_core::permissions::{self, Perm};
use frappe_core::query::{self, ListQuery};
use frappe_core::{Ctx, Error, Registry, Result, Row, document, resource, store};

use crate::costing::project_budgets::{self, NewBudget};
use crate::costing::{accounts, can, check_access, float, readable_names, summary};
use crate::util::{dec, find, get_exchange_rate, get_row, int, s, text, throw};
use crate::{Project, Task, Timesheet};
use crate::{overview, task, timesheet};

/// Nilai form sebagai JSON: teks JSON diurai, nilai lain apa adanya.
fn parsed(value: Value) -> Result<Value> {
    match value {
        Value::String(s) if s.trim_start().starts_with(['{', '[']) => Ok(serde_json::from_str(&s)?),
        other => Ok(other),
    }
}

fn object(value: Value) -> Result<Row> {
    match parsed(value)? {
        Value::Object(row) => Ok(row),
        _ => Ok(Row::new()),
    }
}

fn list(value: Value) -> Result<Vec<Value>> {
    match parsed(value)? {
        Value::Array(items) => Ok(items),
        Value::Null => Ok(Vec::new()),
        other => Ok(vec![other]),
    }
}

fn number(value: &Value) -> usize {
    usize::try_from(cint(value, 0)).unwrap_or(0)
}

fn not_permitted(doctype: &str, name: &str) -> Error {
    Error::PermissionDenied(format!("No permission for {doctype} {name}"))
}

/// Cek permission dokumen `doctype`/`name`.
fn require(ctx: &mut Ctx<'_>, doctype: &str, name: &str, ptype: Perm) -> Result<Row> {
    let row = get_row(ctx, doctype, name)?.ok_or_else(|| Error::not_found(doctype, name.to_string()))?;
    if !permissions::has_permission(ctx, doctype, ptype, Some(&row))? {
        return Err(not_permitted(doctype, name));
    }
    Ok(row)
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct ProjectArgs {
    project: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct SearchArgs {
    txt: String,
    searchfield: String,
    start: Value,
    page_len: Value,
    filters: Value,
}

/// Saring `rows` menurut `txt`, urutkan, lalu potong halamannya.
fn page<T>(rows: Vec<T>, start: &Value, page_len: &Value) -> Vec<T> {
    let limit = match number(page_len) {
        0 => usize::MAX,
        n => n,
    };
    rows.into_iter().skip(number(start)).take(limit).collect()
}

fn contains(row: &Row, key: &str, needle: &str) -> bool {
    text(row, key).to_lowercase().contains(needle)
}

/// `get_users_for_project`: user aktif selain Guest/Administrator yang cocok dengan `txt`.
fn get_users_for_project(ctx: &mut Ctx<'_>, args: SearchArgs) -> Result<Vec<Value>> {
    let needle = args.txt.to_lowercase();
    let allowed: BTreeSet<String> = query::get_list(ctx, "User", &ListQuery::default())?
        .iter()
        .map(|r| text(r, "name").to_string())
        .collect();
    let filters = object(args.filters)?;
    let mut rows: Vec<Row> = find(ctx, "User", &[])?
        .into_iter()
        .filter(|u| {
            let name = text(u, "name");
            let matches = text(u, "name").to_lowercase().starts_with(&needle)
                || contains(u, "full_name", &needle)
                || contains(u, "email", &needle)
                || (!args.searchfield.is_empty() && contains(u, &args.searchfield, &needle));
            allowed.contains(name)
                && int(u, "enabled") == 1
                && name != "Guest"
                && name != "Administrator"
                && filters.iter().all(|(k, v)| u.get(k) == Some(v))
                && matches
        })
        .collect();
    let needle = needle.replace('%', "");
    let position = |u: &Row, key: &str| {
        text(u, key)
            .to_lowercase()
            .find(&needle)
            .filter(|_| !needle.is_empty())
            .unwrap_or(usize::MAX)
    };
    rows.sort_by(|a, b| {
        position(a, "name")
            .cmp(&position(b, "name"))
            .then_with(|| position(a, "full_name").cmp(&position(b, "full_name")))
            .then_with(|| int(b, "idx").cmp(&int(a, "idx")))
            .then_with(|| text(a, "name").cmp(text(b, "name")))
    });
    Ok(page(rows, &args.start, &args.page_len)
        .iter()
        .map(|u| json!([text(u, "name"), text(u, "full_name"), text(u, "email")]))
        .collect())
}

fn get_cost_center_name(ctx: &mut Ctx<'_>, args: ProjectArgs) -> Result<Value> {
    let row = require(ctx, Project::DOCTYPE, &args.project, Perm::Select)?;
    Ok(row.get("cost_center").cloned().unwrap_or(Value::Null))
}

/// `frappe.copy_doc`: field yang boleh disalin, baris anak tanpa identitas.
fn copy_row(ctx: &Ctx<'_>, doctype: &str, source: &Row) -> Result<Row> {
    let meta = ctx.doctype(doctype)?;
    let mut out = source.clone();
    out.retain(|key, value| !value.is_null() && meta.field(key).is_some_and(|f| !f.no_copy));
    for value in out.values_mut() {
        if let Value::Array(rows) = value {
            for row in rows.iter_mut().filter_map(Value::as_object_mut) {
                for key in [
                    "name",
                    "parent",
                    "parentfield",
                    "parenttype",
                    "owner",
                    "creation",
                    "modified",
                    "modified_by",
                    "docstatus",
                    "doctype",
                ] {
                    row.remove(key);
                }
            }
        }
    }
    Ok(out)
}

fn source_doc(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Row> {
    let meta = ctx.doctype(doctype)?;
    document::load(ctx, meta, name)?.ok_or_else(|| Error::not_found(doctype, name.to_string()))
}

/// `copy_tasks`: salin tugas proyek, lalu dependensinya.
fn copy_tasks(ctx: &mut Ctx<'_>, source: &str, target: &str) -> Result<()> {
    let mut tasks = find(ctx, Task::DOCTYPE, &[("project", Value::from(source))])?;
    tasks.sort_by_key(|t| int(t, "lft"));
    let names: Vec<String> = tasks.iter().map(|t| text(t, "name").to_string()).collect();
    let mut copied: BTreeMap<String, String> = BTreeMap::new();
    let mut depends: Vec<(String, Vec<String>)> = Vec::new();
    for name in &names {
        let doc = source_doc(ctx, Task::DOCTYPE, name)?;
        let parent = copied.get(text(&doc, "parent_task")).cloned();
        let mut row = copy_row(ctx, Task::DOCTYPE, &doc)?;
        row.insert("project".into(), Value::from(target));
        row.insert("parent_task".into(), parent.map_or(Value::Null, Value::from));
        row.remove("depends_on");
        row.remove("depends_on_tasks");
        let created = resource::create_doc(ctx, Task::DOCTYPE, row)?;
        copied.insert(name.clone(), text(&created, "name").to_string());
        let wanted: Vec<String> = doc
            .get("depends_on")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .filter_map(|r| r.get("task").and_then(Value::as_str).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        if !wanted.is_empty() {
            depends.push((name.clone(), wanted));
        }
    }
    for (name, wanted) in depends {
        let Some(new_name) = copied.get(&name) else {
            continue;
        };
        let mut doc: Task = document::get(ctx, new_name)?;
        doc.depends_on = wanted
            .iter()
            .map(|t| crate::TaskDependsOn {
                task: Some(copied.get(t).unwrap_or(t).clone()),
                ..crate::TaskDependsOn::default()
            })
            .collect();
        document::save(ctx, &mut doc)?;
    }
    Ok(())
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct DuplicateArgs {
    prev_doc: Value,
    project_name: String,
}

fn create_duplicate_project(ctx: &mut Ctx<'_>, args: DuplicateArgs) -> Result<()> {
    let previous = object(args.prev_doc)?;
    let source = text(&previous, "name").to_string();
    if source.is_empty() {
        return throw("Save the Project before duplicating it");
    }
    require(ctx, Project::DOCTYPE, &source, Perm::Read)?;
    if args.project_name == source {
        return throw("Use a name that is different from previous project name");
    }
    let doc = source_doc(ctx, Project::DOCTYPE, &source)?;
    let mut row = copy_row(ctx, Project::DOCTYPE, &doc)?;
    row.remove("project_template");
    row.insert("project_name".into(), Value::from(args.project_name.as_str()));
    let created = resource::create_doc(ctx, Project::DOCTYPE, row)?;
    let name = text(&created, "name").to_string();
    copy_tasks(ctx, &source, &name)?;
    let template = text(&doc, "project_template");
    if !template.is_empty() {
        store::set_value(
            ctx.store,
            Project::DOCTYPE,
            &name,
            &[("project_template", Value::from(template))],
        )?;
    }
    Ok(())
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct TaskListArgs {
    project: String,
    sort_by: Option<String>,
    sort_order: Option<String>,
    start: Value,
    page_length: Value,
    txt: Option<String>,
}

/// `get_project_tasks`: tugas proyek yang boleh dibaca, terurut; nilai kosong selalu di akhir.
fn get_project_tasks(ctx: &mut Ctx<'_>, args: TaskListArgs) -> Result<Vec<Value>> {
    require(ctx, Project::DOCTYPE, &args.project, Perm::Read)?;
    let sort_by = args.sort_by.unwrap_or_else(|| "creation".to_string());
    let sort_order = args.sort_order.unwrap_or_else(|| "asc".to_string());
    let meta = ctx.doctype(Task::DOCTYPE)?;
    let hidden = permissions::unreadable_fields(ctx, meta)?;
    let field = meta.field(&sort_by);
    let standard = ["name", "owner", "creation", "modified", "modified_by", "idx"];
    let sortable = (standard.contains(&sort_by.as_str())
        || field.is_some_and(|f| f.fieldtype.stores_value()))
        && !hidden.contains(&sort_by);
    if !sortable || !["asc", "desc"].contains(&sort_order.as_str()) {
        return throw(format!("Tasks cannot be sorted by {sort_by} {sort_order}"));
    }
    let options: Vec<String> = field
        .filter(|f| f.fieldtype.as_str() == "Select")
        .and_then(|f| f.options.as_deref())
        .map(|o| o.split('\n').map(str::to_string).collect())
        .unwrap_or_default();
    let numeric = field.is_some_and(|f| f.fieldtype.is_numeric()) || sort_by == "idx";

    let allowed = readable_names(ctx, Task::DOCTYPE)?;
    let needle = args.txt.unwrap_or_default().to_lowercase();
    let mut tasks: Vec<Row> = find(
        ctx,
        Task::DOCTYPE,
        &[("project", Value::from(args.project.as_str()))],
    )?
    .into_iter()
    .filter(|t| {
        allowed.contains(text(t, "name"))
            && (needle.is_empty() || contains(t, "subject", &needle) || contains(t, "name", &needle))
    })
    .collect();
    let key = |t: &Row| -> Option<Value> {
        let value = t.get(&sort_by).cloned().filter(|v| !v.is_null())?;
        if value.as_str() == Some("") {
            return None;
        }
        if options.is_empty() {
            return Some(value);
        }
        let rank = options.iter().position(|o| Some(o.as_str()) == value.as_str());
        rank.map(Value::from)
    };
    let compare = |a: &Value, b: &Value| -> Ordering {
        if numeric || !options.is_empty() {
            flt(a).cmp(&flt(b))
        } else {
            a.as_str().unwrap_or("").cmp(b.as_str().unwrap_or(""))
        }
    };
    tasks.sort_by(|a, b| {
        let order = match (key(a), key(b)) {
            (Some(x), Some(y)) => {
                let order = compare(&x, &y);
                if sort_order == "desc" {
                    order.reverse()
                } else {
                    order
                }
            }
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        };
        order.then_with(|| text(a, "creation").cmp(text(b, "creation")))
    });
    let limit = if args.page_length.is_null() {
        Value::from(50)
    } else {
        args.page_length
    };
    let columns = [
        "name",
        "subject",
        "status",
        "priority",
        "_assign",
        "exp_start_date",
        "exp_end_date",
        "progress",
    ];
    Ok(page(tasks, &args.start, &limit)
        .iter()
        .map(|t| {
            Value::Object(
                columns
                    .iter()
                    .map(|c| ((*c).to_string(), t.get(*c).cloned().unwrap_or(Value::Null)))
                    .collect(),
            )
        })
        .collect())
}

/// Urutan topologis: dependensi lebih dulu.
fn in_dependency_order(dependencies: &BTreeMap<String, Vec<String>>) -> Vec<String> {
    fn visit(
        name: &str,
        dependencies: &BTreeMap<String, Vec<String>>,
        seen: &mut BTreeSet<String>,
        out: &mut Vec<String>,
    ) {
        let Some(wanted) = dependencies.get(name) else {
            return;
        };
        if !seen.insert(name.to_string()) {
            return;
        }
        for other in wanted {
            visit(other, dependencies, seen, out);
        }
        out.push(name.to_string());
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for name in dependencies.keys() {
        visit(name, dependencies, &mut seen, &mut out);
    }
    out
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct ProjectStatusArgs {
    project: String,
    status: String,
}

/// `set_project_status`: proyek dan semua tugasnya menjadi Completed atau Cancelled.
fn set_project_status(ctx: &mut Ctx<'_>, args: ProjectStatusArgs) -> Result<()> {
    if !["Completed", "Cancelled"].contains(&args.status.as_str()) {
        return throw("Status must be Cancelled or Completed");
    }
    let mut project: Project = document::get(ctx, &args.project)?;
    permissions::check_doc(ctx, &project, Perm::Write)?;
    let mut dependencies = BTreeMap::new();
    for row in find(
        ctx,
        Task::DOCTYPE,
        &[("project", Value::from(args.project.as_str()))],
    )? {
        if text(&row, "status") == args.status {
            continue;
        }
        let name = text(&row, "name").to_string();
        let wanted: Vec<String> = find(
            ctx,
            "Task Depends On",
            &[
                ("parent", Value::from(name.as_str())),
                ("parenttype", Value::from("Task")),
            ],
        )?
        .iter()
        .map(|r| text(r, "task").to_string())
        .collect();
        dependencies.insert(name, wanted);
    }
    for name in in_dependency_order(&dependencies) {
        let mut doc: Task = document::get(ctx, &name)?;
        doc.status = Some(args.status.clone());
        ctx.with_flags(
            |f| f.ignore_permissions = true,
            |ctx| document::save(ctx, &mut doc),
        )?;
    }
    // Simpan tugas sudah mengubah proyek, jadi dibaca ulang.
    project = document::get(ctx, &project.base.name)?;
    project.status = Some(args.status);
    document::save(ctx, &mut project)
}

fn update_costing_and_billing(ctx: &mut Ctx<'_>, args: ProjectArgs) -> Result<()> {
    let mut project: Project = document::get(ctx, &args.project)?;
    permissions::check_doc(ctx, &project, Perm::Write)?;
    project.set_consumed_material_cost(ctx)?;
    document::save(ctx, &mut project)
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct NameArgs {
    name: String,
}

fn check_if_child_exists(ctx: &mut Ctx<'_>, args: NameArgs) -> Result<Vec<String>> {
    task::check_if_child_exists(ctx, &args.name)
}

/// `get_project`: pencarian Project menurut field pencarian.
fn get_project(ctx: &mut Ctx<'_>, args: SearchArgs) -> Result<Vec<Value>> {
    let meta = ctx.doctype(Project::DOCTYPE)?;
    let mut fields: Vec<String> = meta
        .search_fields
        .as_deref()
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .map(str::to_string)
        .collect();
    let allowed = readable_names(ctx, Project::DOCTYPE)?;
    let needle = args.txt.to_lowercase();
    let searchfield = if args.searchfield.is_empty() {
        "name".to_string()
    } else {
        args.searchfield
    };
    let mut rows: Vec<Row> = find(ctx, Project::DOCTYPE, &[])?
        .into_iter()
        .filter(|r| {
            allowed.contains(text(r, "name"))
                && (contains(r, &searchfield, &needle) || fields.iter().any(|f| contains(r, f, &needle)))
        })
        .collect();
    rows.sort_by(|a, b| text(a, "name").cmp(text(b, "name")));
    fields.insert(0, "name".to_string());
    Ok(page(rows, &args.start, &args.page_len)
        .iter()
        .map(|r| {
            Value::Array(
                fields
                    .iter()
                    .map(|f| r.get(f).cloned().unwrap_or(Value::Null))
                    .collect(),
            )
        })
        .collect())
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct StatusArgs {
    names: Value,
    status: String,
}

fn set_multiple_status(ctx: &mut Ctx<'_>, args: StatusArgs) -> Result<()> {
    let names: Vec<String> = list(args.names)?
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    task::set_multiple_status(ctx, &names, &args.status)
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct SourceArgs {
    source_name: String,
}

fn make_timesheet(ctx: &mut Ctx<'_>, args: SourceArgs) -> Result<Timesheet> {
    require(ctx, Task::DOCTYPE, &args.source_name, Perm::Read)?;
    permissions::check(ctx, Timesheet::DOCTYPE, Perm::Create, None)?;
    task::make_timesheet(ctx, &args.source_name)
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct ChildrenArgs {
    parent: Option<String>,
    task: Option<String>,
    project: Option<String>,
    is_root: Value,
}

/// `get_children` pohon Task.
fn get_children(ctx: &mut Ctx<'_>, args: ChildrenArgs) -> Result<Vec<Value>> {
    let root = matches!(&args.is_root, Value::Bool(true))
        || args.is_root.as_str() == Some("true")
        || cint(&args.is_root, 0) == 1;
    let parent = match (args.task.as_deref(), args.parent.as_deref()) {
        (Some(task), _) if !task.is_empty() => Some(task),
        (_, Some(parent)) if !parent.is_empty() && !root => Some(parent),
        _ => None,
    };
    let project = args.project.as_deref().filter(|p| !p.is_empty());
    let allowed = readable_names(ctx, Task::DOCTYPE)?;
    let mut tasks = find(ctx, Task::DOCTYPE, &[])?;
    tasks.retain(|t| {
        allowed.contains(text(t, "name"))
            && int(t, "docstatus") < 2
            && text(t, "parent_task") == parent.unwrap_or("")
            && project.is_none_or(|p| text(t, "project") == p)
    });
    tasks.sort_by(|a, b| text(a, "name").cmp(text(b, "name")));
    Ok(tasks
        .iter()
        .map(|t| {
            json!({"value": text(t, "name"), "title": text(t, "subject"),
                "expandable": int(t, "is_group")})
        })
        .collect())
}

/// `add_node` pohon Task.
fn add_node(ctx: &mut Ctx<'_>, mut args: Row) -> Result<()> {
    args.remove("cmd");
    let parent = ["parent_task", "parent"]
        .iter()
        .find_map(|k| args.get(*k).and_then(Value::as_str))
        .filter(|p| {
            !p.is_empty() && *p != "All Tasks" && Some(*p) != args.get("project").and_then(Value::as_str)
        })
        .map(str::to_string);
    let subject = args
        .get("subject")
        .or_else(|| args.get("name"))
        .cloned()
        .unwrap_or(Value::Null);
    let mut data = Row::new();
    data.insert("subject".into(), subject);
    data.insert("parent_task".into(), parent.map_or(Value::Null, Value::from));
    for key in ["project", "is_group"] {
        if let Some(v) = args.get(key) {
            data.insert(key.into(), v.clone());
        }
    }
    resource::create_doc(ctx, Task::DOCTYPE, data)?;
    Ok(())
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct MultipleTasksArgs {
    data: Value,
    parent: String,
    project: Option<String>,
}

fn add_multiple_tasks(ctx: &mut Ctx<'_>, args: MultipleTasksArgs) -> Result<()> {
    let root = args.parent == "All Tasks" || Some(args.parent.as_str()) == args.project.as_deref();
    let (parent, project) = if root {
        (None, args.project.clone())
    } else {
        let project = get_row(ctx, Task::DOCTYPE, &args.parent)?
            .map(|r| text(&r, "project").to_string())
            .filter(|p| !p.is_empty());
        (Some(args.parent.clone()), project)
    };
    for item in list(args.data)? {
        let Some(subject) = item
            .get("subject")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let mut data = Row::new();
        data.insert("subject".into(), Value::from(subject));
        data.insert(
            "parent_task".into(),
            parent.clone().map_or(Value::Null, Value::from),
        );
        data.insert("project".into(), project.clone().map_or(Value::Null, Value::from));
        resource::create_doc(ctx, Task::DOCTYPE, data)?;
    }
    Ok(())
}

/// `get_projectwise_timesheet_data`: baris Timesheet tersubmit yang bisa ditagih dan belum ditagih.
pub fn projectwise_timesheet_data(
    ctx: &mut Ctx<'_>,
    project: Option<&str>,
    parent: Option<&str>,
    range: Option<(&str, &str)>,
    customer: Option<&str>,
) -> Result<Vec<Value>> {
    let sheets = readable_names(ctx, Timesheet::DOCTYPE)?;
    if sheets.is_empty() {
        return Ok(Vec::new());
    }
    let projects = readable_names(ctx, Project::DOCTYPE)?;
    let mut rows = find(
        ctx,
        "Timesheet Detail",
        &[
            ("parenttype", Value::from("Timesheet")),
            ("docstatus", Value::from(1)),
        ],
    )?;
    rows.sort_by(|a, b| text(a, "from_time").cmp(text(b, "from_time")));
    let mut out = Vec::new();
    for row in rows {
        let sheet_name = text(&row, "parent");
        let own = text(&row, "project");
        if int(&row, "is_billable") != 1
            || !text(&row, "sales_invoice").is_empty()
            || !sheets.contains(sheet_name)
            || !(own.is_empty() || projects.contains(own))
            || project.is_some_and(|p| own != p)
            || parent.is_some_and(|p| sheet_name != p)
        {
            continue;
        }
        let date = text(&row, "from_time").get(..10).unwrap_or("");
        if range.is_some_and(|(from, to)| date < from || date > to) {
            continue;
        }
        let sheet = get_row(ctx, Timesheet::DOCTYPE, sheet_name)?.unwrap_or_default();
        let billed_to = text(&sheet, "customer");
        if customer.is_some_and(|c| !billed_to.is_empty() && billed_to != c) {
            continue;
        }
        let pick = |key: &str| row.get(key).cloned().unwrap_or(Value::Null);
        out.push(json!({
            "name": text(&row, "name"), "time_sheet": sheet_name, "from_time": pick("from_time"),
            "to_time": pick("to_time"), "billing_hours": pick("billing_hours"),
            "billing_amount": pick("billing_amount"), "activity_type": pick("activity_type"),
            "description": pick("description"), "currency": text(&sheet, "currency"),
            "project_name": pick("project_name")}));
    }
    Ok(out)
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct TimesheetDataArgs {
    project: Option<String>,
    parent: Option<String>,
    from_time: Option<String>,
    to_time: Option<String>,
    customer: Option<String>,
}

fn filled(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

fn get_projectwise_timesheet_data(ctx: &mut Ctx<'_>, args: TimesheetDataArgs) -> Result<Vec<Value>> {
    let range = filled(&args.from_time).zip(filled(&args.to_time));
    projectwise_timesheet_data(
        ctx,
        filled(&args.project),
        filled(&args.parent),
        range,
        filled(&args.customer),
    )
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct RateArgs {
    timelog: String,
    currency: String,
}

fn get_timesheet_detail_rate(ctx: &mut Ctx<'_>, args: RateArgs) -> Result<f64> {
    let sheets = readable_names(ctx, Timesheet::DOCTYPE)?;
    let Some(log) = get_row(ctx, "Timesheet Detail", &args.timelog)? else {
        return Ok(0.0);
    };
    if !sheets.contains(text(&log, "parent")) {
        return Ok(0.0);
    }
    let amount = dec(&log, "billing_amount");
    let currency = get_row(ctx, Timesheet::DOCTYPE, text(&log, "parent"))?
        .map(|r| text(&r, "currency").to_string())
        .unwrap_or_default();
    if currency.is_empty() {
        return Ok(float(amount));
    }
    let date = ctx.now().date().to_string();
    let rate = get_exchange_rate(ctx, &currency, &args.currency, &date)?;
    Ok(float(amount * rate))
}

/// `get_timesheet`: nama Timesheet tersubmit yang masih bisa ditagih.
fn get_timesheet(ctx: &mut Ctx<'_>, args: SearchArgs) -> Result<Vec<Value>> {
    let sheets = readable_names(ctx, Timesheet::DOCTYPE)?;
    let project = object(args.filters)?;
    let project = text(&project, "project");
    let needle = args.txt.to_lowercase();
    let mut names = BTreeSet::new();
    for log in find(ctx, "Timesheet Detail", &[("docstatus", Value::from(1))])? {
        let parent = text(&log, "parent");
        if !sheets.contains(parent)
            || !parent.to_lowercase().contains(&needle)
            || (!project.is_empty() && text(&log, "project") != project)
        {
            continue;
        }
        let billable = get_row(ctx, Timesheet::DOCTYPE, parent)?.is_some_and(|sheet| {
            ["Submitted", "Payslip"].contains(&text(&sheet, "status"))
                && float(dec(&sheet, "total_billable_amount")) > 0.0
        });
        if billable {
            names.insert(parent.to_string());
        }
    }
    let names: Vec<String> = names.into_iter().collect();
    Ok(page(names, &args.start, &args.page_len)
        .into_iter()
        .map(|n| json!([n]))
        .collect())
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct SheetArgs {
    name: String,
    project: Option<String>,
}

fn get_timesheet_data(ctx: &mut Ctx<'_>, args: SheetArgs) -> Result<Value> {
    let (hours, amount, detail) = if let Some(project) = filled(&args.project) {
        let rows = projectwise_timesheet_data(ctx, Some(project), Some(&args.name), None, None)?;
        match rows.first() {
            // Baris pertama tidak membawa selisih tagihan; sama seperti Python.
            Some(row) => (row["billing_hours"].clone(), Value::Null, row["name"].clone()),
            None => (Value::Null, Value::Null, Value::Null),
        }
    } else {
        let allowed = readable_names(ctx, Timesheet::DOCTYPE)?;
        match get_row(ctx, Timesheet::DOCTYPE, &args.name)?.filter(|_| allowed.contains(&args.name)) {
            Some(sheet) => {
                let billing = dec(&sheet, "total_billable_amount") - dec(&sheet, "total_billed_amount");
                let hours = sheet.get("total_billable_hours").cloned().unwrap_or(Value::Null);
                (hours, json!(float(billing)), Value::Null)
            }
            None => (Value::Null, Value::Null, Value::Null),
        }
    };
    Ok(json!({"billing_hours": hours, "billing_amount": amount, "timesheet_detail": detail}))
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct InvoiceArgs {
    source_name: String,
    item_code: Option<String>,
    customer: Option<String>,
    currency: Option<String>,
}

/// `make_sales_invoice` (Timesheet -> Sales Invoice): dokumen baru yang belum disimpan. Belum:
/// `set_missing_values` Sales Invoice (controller `erp_transactions`).
fn make_sales_invoice(ctx: &mut Ctx<'_>, args: InvoiceArgs) -> Result<Row> {
    let sheet: Timesheet = document::get(ctx, &args.source_name)?;
    permissions::check_doc(ctx, &sheet, Perm::Read)?;
    if sheet.total_billable_hours.is_zero() {
        return throw("Invoice can't be made for zero billing hour");
    }
    if sheet.total_billable_hours == sheet.total_billed_hours {
        return throw("Invoice already created for all billing hours");
    }
    let hours = sheet.total_billable_hours - sheet.total_billed_hours;
    let amount = sheet.total_billable_amount - sheet.total_billed_amount;
    let rate = amount.checked_div(hours).unwrap_or_default();
    let open: Vec<_> = sheet
        .time_logs
        .iter()
        .filter(|l| l.is_billable && s(&l.sales_invoice).is_empty())
        .collect();
    let projects: BTreeSet<&str> = open
        .iter()
        .map(|l| s(&l.project))
        .filter(|p| !p.is_empty())
        .collect();
    let parent_project = s(&sheet.parent_project);
    let project = if parent_project.is_empty() {
        projects.iter().next().copied().filter(|_| projects.len() == 1)
    } else {
        Some(parent_project)
    };

    let mut target = Row::new();
    target.insert("doctype".into(), Value::from("Sales Invoice"));
    target.insert("docstatus".into(), Value::from(0));
    target.insert("company".into(), json!(sheet.company));
    target.insert("project".into(), json!(project));
    if let Some(customer) = filled(&args.customer) {
        target.insert("customer".into(), Value::from(customer));
        let price_list = get_row(ctx, "Customer", customer)?
            .map(|r| text(&r, "default_price_list").to_string())
            .filter(|p| !p.is_empty());
        if let Some(price_list) = price_list {
            target.insert("selling_price_list".into(), Value::from(price_list));
        }
    }
    if let Some(currency) = filled(&args.currency) {
        target.insert("currency".into(), Value::from(currency));
    }
    let items = filled(&args.item_code)
        .map(|item| vec![json!({"item_code": item, "qty": float(hours), "rate": float(rate)})])
        .unwrap_or_default();
    target.insert("items".into(), Value::Array(items));
    let logs: Vec<Value> = open
        .iter()
        .map(|log| {
            json!({"time_sheet": sheet.base.name, "project_name": log.project_name,
                "from_time": log.from_time, "to_time": log.to_time, "billing_hours": log.billing_hours,
                "billing_amount": log.billing_amount, "timesheet_detail": log.base.name,
                "activity_type": log.activity_type, "description": log.description})
        })
        .collect();
    let total_hours: f64 = open.iter().map(|l| float(l.billing_hours)).sum();
    let total_amount: f64 = open.iter().map(|l| float(l.billing_amount)).sum();
    target.insert("timesheets".into(), Value::Array(logs));
    target.insert("total_billing_hours".into(), json!(total_hours));
    target.insert("total_billing_amount".into(), json!(total_amount));
    Ok(target)
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct ActivityCostArgs {
    employee: Option<String>,
    activity_type: Option<String>,
    currency: Option<String>,
    transaction_date: Option<String>,
}

fn get_activity_cost(ctx: &mut Ctx<'_>, args: ActivityCostArgs) -> Result<Value> {
    let refuse = || Error::PermissionDenied("Not permitted".into());
    if !can(ctx, Timesheet::DOCTYPE, Perm::Read)? {
        return Err(refuse());
    }
    let activity = filled(&args.activity_type).ok_or_else(refuse)?;
    require(ctx, "Activity Type", activity, Perm::Select).map_err(|_| refuse())?;
    let employee = filled(&args.employee).unwrap_or("");
    if !employee.is_empty() {
        require(ctx, "Employee", employee, Perm::Select).map_err(|_| refuse())?;
    }
    let date = match filled(&args.transaction_date) {
        Some(date) => date.to_string(),
        None => ctx.now().date().to_string(),
    };
    let currency = filled(&args.currency).unwrap_or("");
    let rate = timesheet::get_activity_cost(ctx, employee, activity, currency, &date)?;
    Ok(rate.map_or_else(
        || json!({}),
        |(costing, billing)| json!({"costing_rate": float(costing), "billing_rate": float(billing)}),
    ))
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct EventArgs {
    start: String,
    end: String,
    filters: Value,
}

/// `get_events` kalender Timesheet.
fn get_events(ctx: &mut Ctx<'_>, args: EventArgs) -> Result<Vec<Value>> {
    let filters = match parsed(args.filters)? {
        Value::Null => Vec::new(),
        value => query::filters_from_json(Timesheet::DOCTYPE, &value)?,
    };
    let sheets: BTreeSet<String> = query::get_list(ctx, Timesheet::DOCTYPE, &ListQuery::filtered(filters))?
        .iter()
        .map(|r| text(r, "name").to_string())
        .collect();
    let mut out = Vec::new();
    for log in find(
        ctx,
        "Timesheet Detail",
        &[("parenttype", Value::from("Timesheet"))],
    )? {
        let parent = text(&log, "parent");
        if !sheets.contains(parent)
            || int(&log, "docstatus") >= 2
            || text(&log, "from_time") > args.end.as_str()
            || text(&log, "to_time") < args.start.as_str()
        {
            continue;
        }
        let hours = float(dec(&log, "hours"));
        out.push(json!({
            "name": text(&log, "name"), "status": int(&log, "docstatus"), "parent": parent,
            "start_date": text(&log, "from_time"), "end_date": text(&log, "to_time"), "hours": hours,
            "activity_type": text(&log, "activity_type"), "project": text(&log, "project"),
            "title": format!("{parent} ({} hrs)", (hours * 100.0).round() / 100.0), "allDay": 0}));
    }
    Ok(out)
}

/// `query_task`: pencarian Task, subjek berawalan `txt` lebih dulu.
fn query_task(ctx: &mut Ctx<'_>, args: SearchArgs) -> Result<Vec<Value>> {
    let allowed = readable_names(ctx, Task::DOCTYPE)?;
    let needle = args.txt.to_lowercase();
    let field = if args.searchfield.is_empty() {
        "name".to_string()
    } else {
        args.searchfield
    };
    let mut rows: Vec<Row> = find(ctx, Task::DOCTYPE, &[])?
        .into_iter()
        .filter(|r| {
            allowed.contains(text(r, "name"))
                && (contains(r, &field, &needle) || contains(r, "subject", &needle))
        })
        .collect();
    let starts = |r: &Row, key: &str| !text(r, key).to_lowercase().starts_with(&needle);
    rows.sort_by(|a, b| {
        starts(a, "subject")
            .cmp(&starts(b, "subject"))
            .then_with(|| starts(a, &field).cmp(&starts(b, &field)))
            .then_with(|| text(a, &field).cmp(text(b, &field)))
            .then_with(|| text(a, "subject").cmp(text(b, "subject")))
    });
    Ok(page(rows, &args.start, &args.page_len)
        .iter()
        .map(|r| json!([text(r, "name"), text(r, "subject")]))
        .collect())
}

fn get_project_overview(ctx: &mut Ctx<'_>, args: ProjectArgs) -> Result<Value> {
    overview::get_project_overview(ctx, &args.project)
}

fn get_project_costing(ctx: &mut Ctx<'_>, args: ProjectArgs) -> Result<Value> {
    summary::get_project_costing(ctx, &args.project)
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct InvoicePageArgs {
    project: String,
    start: Value,
}

fn get_project_invoices(ctx: &mut Ctx<'_>, args: InvoicePageArgs) -> Result<Vec<Row>> {
    summary::get_project_invoices(ctx, &args.project, number(&args.start))
}

fn get_project_accounts(ctx: &mut Ctx<'_>, args: ProjectArgs) -> Result<Value> {
    accounts::get_project_accounts(ctx, &args.project)
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct LedgerArgs {
    project: String,
    root_type: Option<String>,
    start: Value,
    page_length: Value,
}

fn get_ledger_entries(ctx: &mut Ctx<'_>, args: LedgerArgs) -> Result<Vec<Row>> {
    let length = if args.page_length.is_null() {
        20
    } else {
        number(&args.page_length)
    };
    accounts::get_ledger_entries(
        ctx,
        &args.project,
        args.root_type.as_deref(),
        number(&args.start),
        length,
    )
}

fn get_budget_defaults(ctx: &mut Ctx<'_>, args: ProjectArgs) -> Result<Value> {
    project_budgets::get_budget_defaults(ctx, &args.project)
}

fn get_project_budgets(ctx: &mut Ctx<'_>, args: ProjectArgs) -> Result<Value> {
    project_budgets::get_project_budgets(ctx, &args.project)
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct PeriodArgs {
    project: String,
    split: Option<String>,
    from_fiscal_year: Option<String>,
    to_fiscal_year: Option<String>,
}

fn get_budget_periods(ctx: &mut Ctx<'_>, args: PeriodArgs) -> Result<Vec<Value>> {
    project_budgets::get_budget_periods(
        ctx,
        &args.project,
        filled(&args.split).unwrap_or("Monthly"),
        args.from_fiscal_year.as_deref(),
        args.to_fiscal_year.as_deref(),
    )
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct BudgetArgs {
    project: String,
    account: String,
    amount: Value,
    action: String,
    check_from: String,
    split: Option<String>,
    period_amounts: Value,
    from_fiscal_year: Option<String>,
    to_fiscal_year: Option<String>,
}

fn create_project_budget(ctx: &mut Ctx<'_>, args: BudgetArgs) -> Result<String> {
    check_access(ctx, &args.project)?;
    let data = NewBudget {
        account: args.account,
        amount: float(flt(&args.amount)),
        action: args.action,
        check_from: args.check_from,
        split: args.split.unwrap_or_default(),
        period_amounts: list(args.period_amounts)?.iter().map(|v| float(flt(v))).collect(),
        from_fiscal_year: args.from_fiscal_year,
        to_fiscal_year: args.to_fiscal_year,
    };
    project_budgets::create_project_budget(ctx, &args.project, &data)
}

const PROJECT: &str = "erpnext.projects.doctype.project";

/// Mendaftarkan fungsi whitelist Projects.
pub fn register(reg: &mut Registry) {
    let post = |m: Method| m.methods(&["POST"]);
    let get = |m: Method| m.methods(&["GET"]);
    let methods = [
        (
            "project.get_users_for_project",
            Method::new(get_users_for_project),
        ),
        ("project.get_cost_center_name", Method::new(get_cost_center_name)),
        (
            "project.create_duplicate_project",
            post(Method::new(create_duplicate_project)),
        ),
        ("project.get_project_tasks", Method::new(get_project_tasks)),
        (
            "project.set_project_status",
            post(Method::new(set_project_status)),
        ),
        (
            "project.update_costing_and_billing",
            Method::new(update_costing_and_billing),
        ),
        (
            "project_overview.get_project_overview",
            Method::new(get_project_overview),
        ),
        (
            "costing.project_costing.get_project_costing",
            get(Method::new(get_project_costing)),
        ),
        (
            "costing.project_costing.get_project_invoices",
            get(Method::new(get_project_invoices)),
        ),
        (
            "costing.accounts.get_project_accounts",
            get(Method::new(get_project_accounts)),
        ),
        (
            "costing.accounts.get_ledger_entries",
            get(Method::new(get_ledger_entries)),
        ),
        (
            "costing.project_budgets.get_budget_defaults",
            get(Method::new(get_budget_defaults)),
        ),
        (
            "costing.project_budgets.get_project_budgets",
            get(Method::new(get_project_budgets)),
        ),
        (
            "costing.project_budgets.get_budget_periods",
            get(Method::new(get_budget_periods)),
        ),
        (
            "costing.project_budgets.create_project_budget",
            post(Method::new(create_project_budget)),
        ),
    ];
    for (path, method) in methods {
        reg.whitelist(&format!("{PROJECT}.{path}"), method);
    }
    let methods = [
        (
            "task.task.check_if_child_exists",
            Method::new(check_if_child_exists),
        ),
        ("task.task.get_project", Method::new(get_project)),
        (
            "task.task.set_multiple_status",
            post(Method::new(set_multiple_status)),
        ),
        ("task.task.make_timesheet", Method::new(make_timesheet)),
        ("task.task.get_children", Method::new(get_children)),
        ("task.task.add_node", post(Method::new(add_node))),
        (
            "task.task.add_multiple_tasks",
            post(Method::new(add_multiple_tasks)),
        ),
        (
            "timesheet.timesheet.get_projectwise_timesheet_data",
            Method::new(get_projectwise_timesheet_data),
        ),
        (
            "timesheet.timesheet.get_timesheet_detail_rate",
            Method::new(get_timesheet_detail_rate),
        ),
        ("timesheet.timesheet.get_timesheet", Method::new(get_timesheet)),
        (
            "timesheet.timesheet.get_timesheet_data",
            Method::new(get_timesheet_data),
        ),
        (
            "timesheet.timesheet.make_sales_invoice",
            Method::new(make_sales_invoice),
        ),
        (
            "timesheet.timesheet.get_activity_cost",
            Method::new(get_activity_cost),
        ),
        ("timesheet.timesheet.get_events", Method::new(get_events)),
    ];
    for (path, method) in methods {
        reg.whitelist(&format!("erpnext.projects.doctype.{path}"), method);
    }
    reg.whitelist("erpnext.projects.utils.query_task", Method::new(query_task));
}
