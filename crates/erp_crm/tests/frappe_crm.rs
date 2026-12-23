//! Sinkronisasi Frappe CRM: izin, dan Prospect dengan Contact. Berjalan di memori dan PostgreSQL.

use frappe_core::meta::serde_json::{Value, json};
use frappe_core::query::{self, Filter, ListQuery};
use frappe_core::{
    CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, method, single, store, test_store, users,
};

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_crm::register(&mut reg)?;
    Ok(reg)
}

fn call(ctx: &mut Ctx<'_>, args: Value) -> Result<Value> {
    let args = args.as_object().cloned().unwrap_or_default();
    let path = "erpnext.crm.frappe_crm_api.create_prospect_against_crm_deal";
    method::execute(ctx, path, "POST", args)
}

#[test]
fn prospect_from_crm_deal() -> Result<()> {
    let reg = registry()?;
    let mut store_box = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store_box, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    users::add_user(&mut ctx, "Administrator", "Administrator", &[])?;
    let deal = json!({"organization": "PT Uji", "erpnext_company": "_Test Company",
        "contacts": [{"full_name": "Ani", "email": "ani@uji.test"}]});
    assert!(call(&mut ctx, deal.clone()).is_err());

    single::set_value(
        &mut ctx,
        "CRM Settings",
        &[("enable_frappe_crm_data_synchronization", Value::from(1))],
    )?;
    assert!(call(&mut ctx, deal.clone()).is_err());

    let mut row = frappe_core::store::Row::new();
    for (key, value) in [
        ("name", json!("izin-admin")),
        ("parent", json!("CRM Settings")),
        ("parenttype", json!("CRM Settings")),
        ("parentfield", json!("allowed_users")),
        ("user", json!("Administrator")),
        ("idx", json!(1)),
        ("docstatus", json!(0)),
        ("owner", json!("Administrator")),
        ("modified_by", json!("Administrator")),
        ("creation", json!("2026-01-01 00:00:00")),
        ("modified", json!("2026-01-01 00:00:00")),
    ] {
        row.insert(key.into(), value);
    }
    ctx.store.insert("Frappe CRM Allowed User", row)?;

    let name = call(&mut ctx, deal.clone())?;
    // Panggilan kedua memakai Prospect dan Contact yang sama.
    assert_eq!(call(&mut ctx, deal)?, name);
    let list = ListQuery::filtered(vec![Filter::eq("email_id", "ani@uji.test")]);
    assert_eq!(query::get_all(&mut ctx, "Contact Email", &list)?.len(), 1);
    let name = name.as_str().unwrap_or("");
    assert!(store::get(ctx.store, "Prospect", name)?.is_some());
    Ok(())
}
