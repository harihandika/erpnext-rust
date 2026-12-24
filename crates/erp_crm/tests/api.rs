//! Fungsi whitelist CRM lewat `method::execute`, termasuk mapper ke Customer dan Quotation.

use frappe_core::meta::serde_json::{Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, method, resource, test_store, users};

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
    erp_support::register(&mut reg)?;
    erp_crm::register(&mut reg)?;
    Ok(reg)
}

fn call(ctx: &mut Ctx<'_>, path: &str, args: Value) -> Result<Value> {
    let args = args.as_object().cloned().unwrap_or_default();
    method::execute(ctx, path, "POST", args)
}

fn create(ctx: &mut Ctx<'_>, doctype: &str, data: Value) -> Result<String> {
    let data = data.as_object().cloned().unwrap_or_default();
    let row = resource::create_doc(ctx, doctype, data)?;
    Ok(row.get("name").and_then(Value::as_str).unwrap_or("").to_string())
}

#[test]
fn lead_and_opportunity_endpoints() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    users::add_user(&mut ctx, "Administrator", "Administrator", &[])?;

    let lead = create(
        &mut ctx,
        "Lead",
        json!({"first_name": "Sari", "company_name": "PT Uji", "email_id": "sari@example.com"}),
    )?;
    let customer = call(
        &mut ctx,
        "erpnext.crm.doctype.lead.mapper.make_customer",
        json!({"source_name": lead}),
    )?;
    assert_eq!(customer["customer_type"], json!("Company"));
    assert_eq!(customer["customer_name"], json!("PT Uji"));
    assert_eq!(customer["lead_name"], json!(lead));

    let opportunity = create(
        &mut ctx,
        "Opportunity",
        json!({"opportunity_from": "Lead", "party_name": lead, "company": "_Test Company"}),
    )?;
    let quotation = call(
        &mut ctx,
        "erpnext.crm.doctype.opportunity.mapper.make_quotation",
        json!({"source_name": opportunity}),
    )?;
    assert_eq!(quotation["quotation_to"], json!("Lead"));
    assert_eq!(quotation["opportunity"], json!(opportunity));
    // mapper lain dari Lead dan Opportunity
    for (path, source, key) in [
        ("lead.mapper.make_quotation", &lead, "quotation_to"),
        ("lead.mapper.make_opportunity", &lead, "opportunity_from"),
        (
            "opportunity.mapper.make_customer",
            &opportunity,
            "opportunity_name",
        ),
        (
            "opportunity.mapper.make_request_for_quotation",
            &opportunity,
            "doctype",
        ),
        (
            "opportunity.mapper.make_supplier_quotation",
            &opportunity,
            "opportunity",
        ),
    ] {
        let path = format!("erpnext.crm.doctype.{path}");
        let doc = call(&mut ctx, &path, json!({"source_name": source}))?;
        assert!(!doc[key].is_null(), "{path}: {doc}");
    }

    let docs = json!({"doctype": "Lead", "name": lead}).to_string();
    call(
        &mut ctx,
        "erpnext.crm.utils.add_note",
        json!({"docs": docs, "note": "hubungi lagi"}),
    )?;
    let doc: erp_crm::Lead = frappe_core::document::get(&mut ctx, &lead)?;
    assert_eq!(doc.notes.len(), 1);
    let row_id = doc.notes[0].base.name.clone();
    call(
        &mut ctx,
        "erpnext.crm.utils.delete_note",
        json!({"docs": docs, "row_id": row_id}),
    )?;
    let doc: erp_crm::Lead = frappe_core::document::get(&mut ctx, &lead)?;
    assert!(doc.notes.is_empty());

    call(
        &mut ctx,
        "erpnext.crm.doctype.lead.lead.create_prospect_and_contact",
        json!({"docs": docs, "data": {"create_contact": 1, "create_prospect": 1, "prospect_name": "Grup Uji"}}),
    )?;
    let found = call(
        &mut ctx,
        "erpnext.crm.doctype.prospect.prospect.make_customer",
        json!({"source_name": "Grup Uji"}),
    )?;
    assert_eq!(found["customer_name"], json!("Grup Uji"));
    assert_eq!(found["lead_name"], json!(lead));
    Ok(())
}
