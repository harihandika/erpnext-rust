//! `accounts/custom/address.py`: pencarian alamat untuk field Link.
//!
//! Belum: `get_shipping_address` (merender Address Template).

use frappe_core::meta::serde_json::{Value, json};
use frappe_core::method::Method;
use frappe_core::store::Row;
use frappe_core::{Ctx, Registry, Result, permissions};

use crate::common::{flag, object_arg, text, throw};

fn address_query(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    if text(args, "doctype") != "Address" || !ctx.registry.has("Address") {
        return Ok(Value::from(Vec::<Value>::new()));
    }
    let mut filters = object_arg(args, "filters")?;
    let company_address = match filters.remove("is_your_company_address") {
        None | Some(Value::Null) => None,
        Some(value) => match value
            .as_i64()
            .or_else(|| value.as_str().and_then(|v| v.parse().ok()))
        {
            Some(flag @ (0 | 1)) => Some(flag == 1),
            _ => return throw("Invalid company address filter"),
        },
    };
    let mut links = vec![("parenttype", Value::from("Address"))];
    for field in ["link_doctype", "link_name"] {
        if let Some(value) = filters
            .remove(field)
            .filter(|v| v.as_str().is_some_and(|s| !s.is_empty()))
        {
            links.push((field, value));
        }
    }
    let linked: Option<Vec<String>> = if links.len() > 1 {
        let rows = ctx.store.find("Dynamic Link", &links)?;
        Some(rows.iter().map(|r| text(r, "parent").to_string()).collect())
    } else {
        None
    };
    let needle = text(args, "txt").to_lowercase();
    let start = args.get("start").map_or(0, |v| frappe_core::num::cint(v, 0));
    let page = args.get("page_len").map_or(20, |v| frappe_core::num::cint(v, 20));
    let out: Vec<Value> = permissions::get_list(ctx, "Address", &[])?
        .into_iter()
        .filter(|r| !flag(r, "disabled"))
        .filter(|r| filters.iter().all(|(key, value)| r.get(key) == Some(value)))
        .filter(|r| {
            linked
                .as_ref()
                .is_none_or(|l| l.iter().any(|n| n == text(r, "name")))
        })
        .filter(|r| company_address.is_none_or(|wanted| flag(r, "is_your_company_address") == wanted))
        .filter(|r| {
            needle.is_empty()
                || ["name", "address_title", "city"]
                    .iter()
                    .any(|key| text(r, key).to_lowercase().contains(&needle))
        })
        .skip(usize::try_from(start).unwrap_or(0))
        .take(usize::try_from(page).unwrap_or(20))
        .map(|r| json!([r.get("name"), r.get("address_title"), r.get("city")]))
        .collect();
    Ok(Value::from(out))
}

pub fn register(reg: &mut Registry) {
    reg.whitelist(
        "erpnext.accounts.custom.address.address_query",
        Method::new(|ctx: &mut Ctx<'_>, args: Row| address_query(ctx, &args)),
    );
}
