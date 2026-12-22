//! Common Code: tautan dokumen unik per Code List.

use erp_edi::CommonCode;
use frappe_core::meta::serde_json::{self, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, document, test_store};

#[test]
fn link_is_unique_per_code_list() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_edi::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    let code = |list: &str, value: &str| -> Result<CommonCode> {
        Ok(serde_json::from_value(
            json!({"code_list": list, "title": value, "common_code": value,
            "applies_to": [{"link_doctype": "Currency", "link_name": "IDR"}]}),
        )?)
    };
    let mut first = code("A", "360")?;
    document::insert(&mut ctx, &mut first)?;
    document::save(&mut ctx, &mut first)?;
    document::insert(&mut ctx, &mut code("B", "360")?)?;
    let error = document::insert(&mut ctx, &mut code("A", "999")?).expect_err("ganda");
    assert!(
        error.to_string().contains("already linked to Common Code 360"),
        "{error}"
    );
    Ok(())
}
