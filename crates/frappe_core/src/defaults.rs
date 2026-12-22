//! Default global dan per user di `tabDefaultValue`. Port sebagian dari `frappe/defaults.py` dan
//! `frappe.db.get_global`/`set_global`.
//!
//! Belum: cache `defaults::<parent>`, default per user yang digabung dengan default global (`get_defaults`), dan
//! cek User Permission pada `get_global_default`.

use frappe_meta::serde_json::Value;

use crate::store::Row;
use crate::users::insert_raw;
use crate::{Ctx, Result};

/// `parent` untuk default global (`frappe.db.get_global`).
pub const GLOBAL: &str = "__global";
const DEFAULT_VALUE: &str = "DefaultValue";

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn first_value(ctx: &mut Ctx<'_>, key: &str, parent: &str) -> Result<Option<String>> {
    let mut rows = ctx.store.find(
        DEFAULT_VALUE,
        &[("parent", Value::from(parent)), ("defkey", Value::from(key))],
    )?;
    rows.sort_by_key(|r| text(r, "creation").to_string());
    Ok(rows
        .iter()
        .find_map(|r| r.get("defvalue").and_then(Value::as_str).map(str::to_string)))
}

/// `frappe.db.get_default(key, parent)`: nilai pertama menurut `creation` yang bukan null. Bila kunci tidak ada,
/// dicoba lagi dengan `scrub(key)` seperti `get_defaults`.
pub fn get_default(ctx: &mut Ctx<'_>, key: &str, parent: &str) -> Result<Option<String>> {
    if let Some(v) = first_value(ctx, key, parent)? {
        return Ok(Some(v));
    }
    let scrubbed = key.replace([' ', '-'], "_").to_lowercase();
    if scrubbed == key {
        return Ok(None);
    }
    first_value(ctx, &scrubbed, parent)
}

/// `frappe.defaults.set_default(key, value, parent)`: baris lama untuk kunci itu dihapus lalu nilai baru disisipkan.
/// `None` hanya menghapus.
pub fn set_default(ctx: &mut Ctx<'_>, key: &str, value: Option<&str>, parent: &str) -> Result<()> {
    ctx.transaction(|ctx| {
        let filters = [("defkey", Value::from(key)), ("parent", Value::from(parent))];
        let current = ctx.store.find(DEFAULT_VALUE, &filters)?;
        // Python membandingkan dengan `cstr(value)`, jadi `None` sama dengan "".
        let unchanged = current.first().is_some_and(|row| {
            row.get("defvalue").and_then(Value::as_str) == Some(value.unwrap_or_default())
        });
        if unchanged {
            return Ok(());
        }
        ctx.store.delete(DEFAULT_VALUE, &filters)?;
        if let Some(value) = value {
            let row: Row = [
                ("parent", parent),
                ("parenttype", "__default"),
                ("parentfield", "system_defaults"),
                ("defkey", key),
                ("defvalue", value),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), Value::from(v)))
            .collect();
            insert_raw(ctx, DEFAULT_VALUE, row)?;
        }
        Ok(())
    })
}

/// `frappe.db.get_global(key)`.
pub fn get_global(ctx: &mut Ctx<'_>, key: &str) -> Result<Option<String>> {
    get_default(ctx, key, GLOBAL)
}

/// `frappe.db.set_global(key, value)`.
pub fn set_global(ctx: &mut Ctx<'_>, key: &str, value: Option<&str>) -> Result<()> {
    set_default(ctx, key, value, GLOBAL)
}
