//! Fungsi whitelist Support lewat `method::execute`, dan `make_task`. Berjalan di memori dan PostgreSQL.

use frappe_core::meta::serde_json::{Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, method, resource, test_store, users};

/// DocType Task tiruan: erp_projects ada di lapisan atas Support.
const TASK: &str = r#"{"name": "Task", "module": "Projects", "fields": [
    {"fieldname": "subject", "fieldtype": "Data"},
    {"fieldname": "status", "fieldtype": "Data"}]}"#;

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_support::register(&mut reg)?;
    reg.load_json(&[TASK])?;
    Ok(reg)
}

fn call(ctx: &mut Ctx<'_>, http: &str, path: &str, args: Value) -> Result<Value> {
    let args = args.as_object().cloned().unwrap_or_default();
    method::execute(ctx, path, http, args)
}

#[test]
fn issue_endpoints() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    users::add_user(&mut ctx, "Administrator", "Administrator", &[])?;

    let data = json!({"subject": "Printer mati"});
    let data = data.as_object().cloned().unwrap_or_default();
    let issue = resource::create_doc(&mut ctx, "Issue", data)?;
    let name = issue.get("name").cloned().unwrap_or(Value::Null);

    let task = call(
        &mut ctx,
        "GET",
        "erpnext.support.doctype.issue.issue.make_task",
        json!({"source_name": name}),
    )?;
    assert_eq!(task["doctype"], json!("Task"));
    assert_eq!(task["subject"], json!("Printer mati"));
    assert_eq!(task["status"], json!("Open"));

    call(
        &mut ctx,
        "POST",
        "erpnext.support.doctype.issue.issue.set_multiple_status",
        json!({"names": [name], "status": "Closed"}),
    )?;
    let task = call(
        &mut ctx,
        "GET",
        "erpnext.support.doctype.issue.issue.make_task",
        json!({"source_name": name}),
    )?;
    assert_eq!(task["status"], json!("Closed"));

    let doctypes = call(
        &mut ctx,
        "GET",
        "erpnext.support.doctype.service_level_agreement.service_level_agreement.get_sla_doctypes",
        json!({}),
    )?;
    assert_eq!(doctypes, json!([]));
    Ok(())
}
