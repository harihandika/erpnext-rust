//! Setting site dari System Settings ke `Ctx` (`frappe_core::site`) dan koneksi PostgreSQL dari site config
//! (`PgStore::connect_site`, `PgPool`).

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

/// `db_*` site config dari `FRAPPE_TEST_PG_URL` (None bila tidak diset). URL tidak pernah dicetak.
#[cfg(feature = "postgres")]
fn test_site() -> Result<Option<DbConfig>> {
    let Ok(url) = std::env::var("FRAPPE_TEST_PG_URL") else {
        return Ok(None);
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
    DbConfig::from_conf_with(&conf, |_| None).map(Some)
}

/// Dengan `FRAPPE_TEST_PG_URL`: sambung memakai `db_*` site config, lalu cek `search_path` dan isolasi
/// `REPEATABLE READ` seperti Frappe.
#[cfg(feature = "postgres")]
#[test]
fn connects_like_frappe_postgres() -> Result<()> {
    let Some(site) = test_site()? else {
        return Ok(());
    };
    let mut store = frappe_core::PgStore::connect_site(&site)?;
    store.execute(
        "do $$ begin \
           if current_setting('transaction_isolation') <> 'repeatable read' \
              or position('public' in current_setting('search_path')) = 0 then \
             raise exception 'sesi tidak seperti Frappe'; \
           end if; \
         end $$",
    )
}

/// Kolom yang ditambahkan proses lain sesudah koneksi pool menyimpan daftar kolom tetap ikut ditulis oleh
/// `insert` dan `update` berikutnya, bukan dibuang diam-diam.
#[cfg(feature = "postgres")]
#[test]
fn pooled_writes_see_new_columns() -> Result<()> {
    use std::sync::Arc;

    use frappe_core::{PgPool, PgStore, Row, Store};

    let Some(site) = test_site()? else {
        return Ok(());
    };
    let doctype = format!("Column Probe {}", std::process::id());
    let table = format!("\"tab{doctype}\"");
    let row = |name: &str| -> Row {
        let row = json!({"name": name, "idx": 0, "note": name});
        row.as_object().cloned().unwrap_or_default()
    };
    let mut other = PgStore::connect_site(&site)?;
    other.execute(&format!(
        "drop table if exists {table}; create table {table} (name varchar(140) primary key, idx bigint)"
    ))?;
    let pool = Arc::new(PgPool::new(site, 1));
    pool.get()?.insert(&doctype, row("a"))?;
    other.execute(&format!("alter table {table} add column note varchar(140)"))?;
    let rows = {
        let mut store = pool.get()?;
        store.insert(&doctype, row("b"))?;
        store.update(&doctype, row("a"))?;
        store.find(&doctype, &[])?
    };
    other.execute(&format!("drop table {table}"))?;
    let notes: Vec<_> = rows.iter().map(|r| r.get("note").cloned()).collect();
    assert_eq!(notes, [Some(json!("a")), Some(json!("b"))]);
    Ok(())
}

/// Pool: koneksi dipakai ulang (tabel temp sesi masih ada), transaksi yang tertinggal di-rollback, jumlah koneksi
/// dibatasi, dan koneksi yang terlalu lama menganggur diganti.
#[cfg(feature = "postgres")]
#[test]
fn pool_reuses_rolls_back_and_limits() -> Result<()> {
    use std::sync::Arc;
    use std::time::Duration;

    use frappe_core::{PgPool, Store};

    let Some(site) = test_site()? else {
        return Ok(());
    };
    let pool = Arc::new(PgPool::new(site.clone(), 2).checkout_timeout(Duration::from_millis(200)));
    {
        let mut store = pool.get()?;
        store.execute("create temp table pool_probe (n int)")?;
        store.begin()?;
        store.execute("insert into pool_probe values (1)")?;
    }
    assert_eq!((pool.open_connections(), pool.idle_connections()), (1, 1));
    let mut a = pool.get()?;
    a.execute(
        "do $$ begin \
           if (select count(*) from pool_probe) > 0 then \
             raise exception 'transaksi yang tertinggal tidak di-rollback'; \
           end if; \
         end $$",
    )?;
    let _b = pool.get()?;
    assert_eq!(pool.open_connections(), 2);
    let full = pool.get().err().map(|e| e.to_string()).unwrap_or_default();
    assert!(full.contains("pool koneksi penuh"), "{full}");
    drop(a);
    let _c = pool.get()?;
    assert_eq!(
        pool.open_connections(),
        2,
        "koneksi yang dikembalikan dipakai lagi"
    );

    let fresh = Arc::new(PgPool::new(site, 1).idle_timeout(Duration::ZERO));
    fresh.get()?.execute("create temp table pool_probe (n int)")?;
    fresh.get()?.execute("create temp table pool_probe (n int)")?;
    assert_eq!(
        fresh.open_connections(),
        1,
        "koneksi lama ditutup, bukan ditambah"
    );
    Ok(())
}
