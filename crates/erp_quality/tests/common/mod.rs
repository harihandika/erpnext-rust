//! Fixture tes bersama: registri Quality + DocType inti Frappe + target Link minimal, store berisi pengguna,
//! role, dan UOM, serta jam beku.
#![allow(dead_code)]

use std::cell::Cell;

use frappe_core::meta::DocType;
use frappe_core::meta::chrono::{Duration, NaiveDate, NaiveDateTime};
use frappe_core::meta::serde::de::DeserializeOwned;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{Ctx, Registry, Result, Row, Store, test_store, users};

thread_local! {
    static TODAY: Cell<NaiveDateTime> = Cell::new(at("2026-12-21"));
    static TICK: Cell<i64> = const { Cell::new(0) };
}

/// `YYYY-MM-DD` pukul 08:00.
pub fn at(day: &str) -> NaiveDateTime {
    NaiveDate::parse_from_str(day, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.and_hms_opt(8, 0, 0))
        .unwrap_or_default()
}

/// Seperti `freeze_time(day)` di tes Python (per thread tes), pukul 08:00.
pub fn freeze(day: &str) {
    TODAY.with(|t| t.set(at(day)));
}

/// `freeze_time` ke menit tertentu, mis. `"2026-12-22 00:55"`.
pub fn freeze_at(minute: &str) {
    let t = NaiveDateTime::parse_from_str(minute, "%Y-%m-%d %H:%M").unwrap_or_default();
    TODAY.with(|c| c.set(t));
}

/// Jam beku; maju 1 mikrodetik per panggilan agar `modified` tiap simpan berbeda.
pub fn frozen() -> NaiveDateTime {
    let tick = TICK.with(|t| {
        t.set(t.get() + 1);
        t.get()
    });
    TODAY.with(Cell::get) + Duration::microseconds(tick)
}

/// Objek JSON sebagai [`Row`].
pub fn row(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

/// Registri DocType Quality dan DocType inti Frappe, ditambah UOM minimal sebagai target Link.
pub fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    erp_quality::register(&mut reg)?.load_json(frappe_core::CORE_DOCTYPE_JSON)?;
    reg.add(DocType::from_json(
        &json!({"name": "UOM", "module": "Setup"}).to_string(),
    )?);
    Ok(reg)
}

/// Role standar yang dipakai tes Quality (semuanya punya desk access).
const ROLES: [&str; 4] = ["System Manager", "Quality Manager", "Stock User", "Employee"];

/// Registri dan store berisi pengguna `Administrator`, role standar, dan UOM `Percent`. Store-nya PostgreSQL bila
/// `FRAPPE_TEST_PG_URL` di-set, jika tidak di memori (lihat `frappe_core::test_store`).
pub fn setup() -> Result<(Registry, Box<dyn Store>)> {
    let reg = registry()?;
    let mut s = test_store(&reg)?;
    seed(&reg, &mut *s)?;
    Ok((reg, s))
}

/// Isi awal [`setup`] untuk store yang dibuat sendiri (mis. `PgStore::temp_schema` di tes konkurensi).
pub fn seed(reg: &Registry, s: &mut dyn Store) -> Result<()> {
    {
        let mut c = ctx(s, reg);
        users::add_user(&mut c, "Administrator", "Administrator", &[])?;
        for role in ROLES {
            users::add_role(&mut c, role, true)?;
        }
    }
    s.insert("UOM", row(json!({"name": "Percent"})))
}

/// `make_fenced_user(email, roles)` dari `erpnext/tests/permission_test_utils.py`.
pub fn fenced_user(ctx: &mut Ctx<'_>, email: &str, roles: &[&str]) -> Result<String> {
    let first_name = email.split('@').next().unwrap_or(email);
    users::add_user(ctx, email, first_name, roles)?;
    Ok(email.to_string())
}

/// Konteks sebagai `Administrator` dengan jam beku.
pub fn ctx<'a>(store: &'a mut dyn Store, reg: &'a Registry) -> Ctx<'a> {
    let mut ctx = Ctx::new(store, reg, "Administrator");
    ctx.clock = frozen;
    ctx
}

/// Dokumen dari dict seperti `frappe.get_doc({...})` (default diisi saat insert).
pub fn doc<T: DeserializeOwned>(v: Value) -> Result<T> {
    Ok(serde_json::from_value(v)?)
}
