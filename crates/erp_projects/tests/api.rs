//! Fungsi whitelist Projects lewat `method::execute`: daftar tugas, costing, Overview, salin, dan status proyek.

use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::query::{self, Filter, ListQuery};
use frappe_core::{
    CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, method, resource, single, test_store, users,
};

// PostgreSQL di CI kehabisan lock bila banyak skema tes dibuat sekaligus.
static DB: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn lock_db() -> std::sync::MutexGuard<'static, ()> {
    DB.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    erp_stock::register(&mut reg)?;
    erp_accounts::register(&mut reg)?;
    erp_selling::register(&mut reg)?;
    erp_buying::register(&mut reg)?;
    reg.load_json(erp_party::DOCTYPE_JSON)?;
    erp_projects::register(&mut reg)?;
    Ok(reg)
}

fn call(ctx: &mut Ctx<'_>, http: &str, path: &str, args: Value) -> Result<Value> {
    let args = args.as_object().cloned().unwrap_or_default();
    method::execute(ctx, path, http, args)
}

fn create(ctx: &mut Ctx<'_>, doctype: &str, data: Value) -> Result<String> {
    let data = data.as_object().cloned().unwrap_or_default();
    let row = resource::create_doc(ctx, doctype, data)?;
    Ok(row.get("name").and_then(Value::as_str).unwrap_or("").to_string())
}

fn put(ctx: &mut Ctx<'_>, doctype: &str, name: &str, value: Value) -> Result<()> {
    let mut row = value.as_object().cloned().unwrap_or_default();
    row.insert("name".into(), name.into());
    for (key, default) in [
        ("creation", json!("2026-01-01 00:00:00")),
        ("modified", json!("2026-01-01 00:00:00")),
        ("owner", json!("Administrator")),
        ("modified_by", json!("Administrator")),
        ("idx", json!(0)),
    ] {
        row.entry(key).or_insert(default);
    }
    ctx.store.insert(doctype, row)
}

fn project_of(ctx: &mut Ctx<'_>, project_name: &str) -> Result<String> {
    let list = ListQuery::filtered(vec![Filter::eq("project_name", project_name)]);
    let rows = query::get_all(ctx, "Project", &list)?;
    Ok(rows
        .first()
        .and_then(|r| r.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string())
}

#[test]
fn project_endpoints() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    users::add_user(&mut ctx, "Administrator", "Administrator", &[])?;

    let project = create(
        &mut ctx,
        "Project",
        json!({"project_name": "Uji API", "company": "_Test Company"}),
    )?;
    let first = create(&mut ctx, "Task", json!({"subject": "Desain", "project": project}))?;
    create(
        &mut ctx,
        "Task",
        json!({"subject": "Bangun", "project": project, "depends_on": [{"task": first}]}),
    )?;
    put(
        &mut ctx,
        "Sales Invoice",
        "SI-UJI-1",
        json!({"project": project, "posting_date": "2026-02-01", "docstatus": 1}),
    )?;
    put(
        &mut ctx,
        "Sales Invoice Item",
        "SII-UJI-1",
        json!({"parent": "SI-UJI-1", "parenttype": "Sales Invoice", "parentfield": "items",
            "docstatus": 1, "base_net_amount": 500}),
    )?;

    // Pengguna proyek mendapat DocShare baca, dan kehilangannya saat dikeluarkan.
    let shared = create(
        &mut ctx,
        "Project",
        json!({"project_name": "Uji Bagi", "company": "_Test Company",
            "users": [{"user": "Administrator"}]}),
    )?;
    let list = ListQuery::filtered(vec![Filter::eq("share_name", shared.as_str())]);
    assert_eq!(query::get_all(&mut ctx, "DocShare", &list)?.len(), 1);
    let mut change = frappe_core::Row::new();
    change.insert("users".into(), json!([]));
    resource::update_doc(&mut ctx, "Project", &shared, change)?;
    assert_eq!(query::get_all(&mut ctx, "DocShare", &list)?.len(), 0);

    let path = "erpnext.projects.doctype.project.project.get_project_tasks";
    let tasks = call(
        &mut ctx,
        "GET",
        path,
        json!({"project": project, "sort_by": "subject"}),
    )?;
    assert_eq!(tasks[0]["subject"], json!("Bangun"));
    assert_eq!(tasks[1]["subject"], json!("Desain"));

    let costing = call(
        &mut ctx,
        "GET",
        "erpnext.projects.doctype.project.costing.project_costing.get_project_costing",
        json!({"project": project}),
    )?;
    assert_eq!(costing["summary"]["billed"], json!(500.0));
    assert_eq!(costing["monthly"][0]["month"], json!("2026-02"));
    assert_eq!(costing["billing"]["invoice_count"], json!(1));

    let overview = call(
        &mut ctx,
        "GET",
        "erpnext.projects.doctype.project.project_overview.get_project_overview",
        json!({"project": project}),
    )?;
    assert_eq!(overview["summary"]["task_count"], json!(2));

    call(
        &mut ctx,
        "POST",
        "erpnext.projects.doctype.project.project.create_duplicate_project",
        json!({"prev_doc": {"name": project}, "project_name": "Uji Salinan"}),
    )?;
    let copy = project_of(&mut ctx, "Uji Salinan")?;
    let tasks = call(&mut ctx, "GET", path, json!({"project": copy}))?;
    assert_eq!(tasks.as_array().map(Vec::len), Some(2));

    call(
        &mut ctx,
        "POST",
        "erpnext.projects.doctype.project.project.set_project_status",
        json!({"project": project, "status": "Completed"}),
    )?;
    let tasks = call(&mut ctx, "GET", path, json!({"project": project}))?;
    assert_eq!(tasks[0]["status"], json!("Completed"));
    assert_eq!(tasks[1]["status"], json!("Completed"));
    Ok(())
}

/// `update_project_sales_billing` (PRJ-08-005): total penjualan, tagihan, dan pembelian proyek dihitung ulang.
#[test]
fn sales_billing_job_updates_project_totals() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    users::add_user(&mut ctx, "Administrator", "Administrator", &[])?;
    single::set_value(
        &mut ctx,
        "Selling Settings",
        &[("sales_update_frequency", json!("Daily"))],
    )?;
    let project = create(
        &mut ctx,
        "Project",
        json!({"project_name": "Uji Tagihan", "company": "_Test Company"}),
    )?;
    for (doctype, child, name, amount) in [
        ("Sales Order", "Sales Order Item", "SO-UJI-9", 800),
        ("Sales Invoice", "Sales Invoice Item", "SI-UJI-9", 500),
        ("Purchase Invoice", "Purchase Invoice Item", "PI-UJI-9", 200),
    ] {
        put(
            &mut ctx,
            doctype,
            name,
            json!({"project": project, "posting_date": "2026-02-01", "docstatus": 1}),
        )?;
        put(
            &mut ctx,
            child,
            &format!("{name}-1"),
            json!({"parent": name, "parenttype": doctype, "parentfield": "items", "docstatus": 1,
                "base_net_amount": amount}),
        )?;
    }
    erp_projects::project::update_project_sales_billing(&mut ctx)?;
    let doc: erp_projects::Project = frappe_core::document::get(&mut ctx, &project)?;
    assert_eq!(doc.total_sales_amount, Decimal::from(800));
    assert_eq!(doc.total_billed_amount, Decimal::from(500));
    assert_eq!(doc.total_purchase_cost, Decimal::from(200));
    assert_eq!(doc.gross_margin, Decimal::from(300));
    Ok(())
}
