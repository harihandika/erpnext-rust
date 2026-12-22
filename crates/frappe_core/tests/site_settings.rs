//! Setting site dari System Settings ke `Ctx` (`frappe_core::site`) dan koneksi PostgreSQL dari site config
//! (`PgStore::connect_site`).

use frappe_core::conf::{DbConfig, SiteConfig};
use frappe_core::meta::chrono::{NaiveDate, NaiveDateTime};
use frappe_core::meta::serde_json::json;
use frappe_core::num::Rounding;
use frappe_core::{Ctx, Error, Registry, Result, single, site, test_store};

fn noon() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 7, 1)
        .and_then(|d| d.and_hms_opt(12, 0, 0))
        .unwrap_or_default()
}

#[test]
fn system_settings_reach_ctx() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(frappe_core::CORE_DOCTYPE_JSON)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = noon;

    site::apply_system_settings(&mut ctx)?;
    assert_eq!(ctx.utc_offset_secs, 19800, "System Settings kosong: Asia/Kolkata");
    assert_eq!(ctx.numbers.rounding, Rounding::BankersLegacy);
    assert_eq!(ctx.numbers.number_format_precision, 2);

    let settings = [
        ("time_zone", json!("Asia/Jakarta")),
        ("number_format", json!("#.###,##")),
        ("float_precision", json!("4")),
        ("currency_precision", json!("0")),
        ("rounding_method", json!("Commercial Rounding")),
        ("apply_strict_user_permissions", json!(1)),
    ];
    single::set_value(&mut ctx, "System Settings", &settings)?;
    site::apply_system_settings(&mut ctx)?;
    assert_eq!(ctx.utc_offset_secs, 25200);
    assert_eq!(ctx.now().format("%H:%M").to_string(), "19:00");
    assert_eq!(ctx.numbers.rounding, Rounding::Commercial);
    assert_eq!(ctx.numbers.float_precision, Some(4));
    assert_eq!(
        ctx.numbers.currency_precision, None,
        "0 berarti ikut format angka"
    );
    assert!(ctx.permission.strict_user_permissions);
    assert!(!ctx.permission.disable_document_sharing);

    single::set_value(
        &mut ctx,
        "System Settings",
        &[("time_zone", json!("Europe/Berlin"))],
    )?;
    site::apply_system_settings(&mut ctx)?;
    assert_eq!(ctx.utc_offset_secs, 7200, "DST musim panas");
    Ok(())
}

#[test]
fn only_postgres_is_supported() -> Result<()> {
    let conf = SiteConfig {
        values: json!({"db_name": "_1a2b"})
            .as_object()
            .cloned()
            .unwrap_or_default(),
    };
    let mariadb = DbConfig::from_conf_with(&conf, |_| None)?;
    #[cfg(feature = "postgres")]
    {
        let error = frappe_core::PgStore::connect_site(&mariadb).err();
        assert!(matches!(error, Some(Error::Database(m)) if m.contains("mariadb")));
    }
    assert_eq!(mariadb.db_type, "mariadb");
    Ok(())
}

/// Dengan `FRAPPE_TEST_PG_URL`: sambung memakai `db_*` site config, lalu cek `search_path` dan isolasi
/// `REPEATABLE READ` seperti Frappe.
#[cfg(feature = "postgres")]
#[test]
fn connects_like_frappe_postgres() -> Result<()> {
    let Ok(url) = std::env::var("FRAPPE_TEST_PG_URL") else {
        return Ok(());
    };
    let parsed: postgres::Config = url
        .parse()
        .map_err(|_| Error::validation("FRAPPE_TEST_PG_URL tidak valid"))?;
    let host = parsed.get_hosts().iter().find_map(|h| match h {
        postgres::config::Host::Tcp(host) => Some(host.clone()),
        _ => None,
    });
    let password = parsed
        .get_password()
        .map(|p| String::from_utf8_lossy(p).into_owned());
    let values = json!({
        "db_type": "postgres",
        "db_host": host,
        "db_port": parsed.get_ports().first().copied().unwrap_or(5432),
        "db_user": parsed.get_user(),
        "db_password": password,
        "db_name": parsed.get_dbname(),
    });
    let conf = SiteConfig {
        values: values.as_object().cloned().unwrap_or_default(),
    };
    let mut store = frappe_core::PgStore::connect_site(&DbConfig::from_conf_with(&conf, |_| None)?)?;
    store.execute(
        "do $$ begin \
           if current_setting('transaction_isolation') <> 'repeatable read' \
              or position('public' in current_setting('search_path')) = 0 then \
             raise exception 'sesi tidak seperti Frappe'; \
           end if; \
         end $$",
    )
}
