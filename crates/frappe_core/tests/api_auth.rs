//! Autentikasi token API (`frappe/auth.py`: `validate_auth`, `validate_api_key_secret`, `validate_ip_address`).
//! Port dari `TestAuth`/`test_api_key_auth` di `frappe/tests/test_api.py` dan `test_auth.py`.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use frappe_core::auth::{self, validate_auth};
use frappe_core::conf::SiteConfig;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::{Ctx, Error, Registry, Result, Store, single, store, test_store, users};

const USER: &str = "api@example.com";
const KEY: &str = "4f1c2a9e8b7d6c5";
const SECRET: &str = "9a8b7c6d5e4f3a2";
// Python: hmac.new(encryption_key.encode("utf-8"), SECRET.encode("utf-8"), hashlib.sha256).hexdigest()
const SECRET_HASH: &str = "fa65d31c79de1a6b8a0d5b2c03f9933197f4feb069885845d273641e4f5d4718";

fn conf() -> SiteConfig {
    conf_with_key("cw_0x689RpI-jtRR7oE8h_eQsKImvJapLeSbXpwF4e4=")
}

fn conf_with_key(key: &str) -> SiteConfig {
    let values = json!({"encryption_key": key});
    SiteConfig {
        values: values.as_object().cloned().unwrap_or_default(),
    }
}

fn add_api_user(store: &mut dyn Store, reg: &Registry) -> Result<()> {
    let mut admin = Ctx::new(store, reg, "Administrator");
    users::add_user(&mut admin, USER, "Api", &["System Manager"])?;
    store::set_value(&mut *admin.store, "User", USER, &[("api_key", Value::from(KEY))])
}

fn setup_fernet(store: &mut dyn Store, reg: &Registry) -> Result<()> {
    add_api_user(store, reg)?;
    let mut admin = Ctx::new(store, reg, "Administrator");
    auth::set_encrypted_password(&mut admin, &conf(), "User", USER, "api_secret", SECRET)
}

fn setup(reg: &Registry) -> Result<Box<dyn Store>> {
    let mut store = test_store(reg)?;
    setup_fernet(&mut *store, reg)?;
    Ok(store)
}

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(frappe_core::CORE_DOCTYPE_JSON)?;
    Ok(reg)
}

fn login(store: &mut dyn Store, reg: &Registry, header: Option<&str>, ip: Option<&str>) -> Result<String> {
    let mut guest = Ctx::new(store, reg, "Guest");
    validate_auth(&mut guest, &conf(), header, ip)
}

fn rejected(r: Result<String>) -> bool {
    matches!(r, Err(Error::Authentication(m)) if m.is_empty())
}

#[test]
fn token_and_basic_auth() -> Result<()> {
    let reg = registry()?;
    let mut store = setup(&reg)?;
    assert!(store.password_hash("User", USER, "api_secret")?.is_none());
    let stored = store.encrypted_password("User", USER, "api_secret")?;
    assert!(
        stored
            .as_deref()
            .is_some_and(|t| t != SECRET && t.starts_with("gAAAAA")),
        "secret disimpan sebagai token Fernet: {stored:?}"
    );

    let token = format!("token {KEY}:{SECRET}");
    assert_eq!(login(&mut *store, &reg, Some(&token), None)?, USER);
    let basic = format!("Basic {}", STANDARD.encode(format!("{KEY}:{SECRET}")));
    assert_eq!(login(&mut *store, &reg, Some(&basic), None)?, USER);

    assert_eq!(login(&mut *store, &reg, None, None)?, "Guest");
    assert_eq!(
        login(&mut *store, &reg, Some("token"), None)?,
        "Guest",
        "satu bagian"
    );
    for header in [
        format!("token {KEY}:salah"),
        format!("token lain:{SECRET}"),
        format!("token {KEY}:"),
        format!("token {KEY}"),
        "Bearer abc".to_string(),
    ] {
        assert!(
            rejected(login(&mut *store, &reg, Some(&header), None)),
            "{header}"
        );
    }
    let bad = login(&mut *store, &reg, Some("Basic !!!"), None);
    assert!(
        matches!(&bad, Err(e) if e.kind() == "InvalidAuthorizationToken" && e.http_status() == 400),
        "{bad:?}"
    );

    store::set_value(&mut *store, "User", USER, &[("enabled", Value::from(0))])?;
    assert!(
        rejected(login(&mut *store, &reg, Some(&token), None)),
        "user nonaktif"
    );
    Ok(())
}

#[test]
fn token_and_basic_auth_with_python_hash() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    add_api_user(&mut *store, &reg)?;
    let token = format!("token {KEY}:{SECRET}");
    assert!(
        rejected(login(&mut *store, &reg, Some(&token), None)),
        "tanpa secret"
    );
    store.set_password_hash("User", USER, "api_secret", SECRET_HASH)?;
    assert!(store.encrypted_password("User", USER, "api_secret")?.is_none());

    let basic = format!("Basic {}", STANDARD.encode(format!("{KEY}:{SECRET}")));
    assert_eq!(login(&mut *store, &reg, Some(&token), None)?, USER);
    assert_eq!(login(&mut *store, &reg, Some(&basic), None)?, USER);
    let wrong = format!("token {KEY}:salah");
    assert!(rejected(login(&mut *store, &reg, Some(&wrong), None)));

    store::set_value(&mut *store, "User", USER, &[("enabled", Value::from(0))])?;
    assert!(rejected(login(&mut *store, &reg, Some(&token), None)));
    Ok(())
}

#[test]
fn invalid_hash_never_falls_back_to_fernet() -> Result<()> {
    let reg = registry()?;
    // MemoryStore menyimpan hash dan Fernet terpisah, sehingga keduanya bisa ada sekaligus.
    let mut store = store::MemoryStore::default();
    setup_fernet(&mut store, &reg)?;
    let token = format!("token {KEY}:{SECRET}");
    assert_eq!(login(&mut store, &reg, Some(&token), None)?, USER);
    let wrong = "0".repeat(64);
    for hash in [wrong.as_str(), "", "bukan-hex"] {
        store.set_password_hash("User", USER, "api_secret", hash)?;
        assert!(store.encrypted_password("User", USER, "api_secret")?.is_some());
        assert!(rejected(login(&mut store, &reg, Some(&token), None)));
    }
    Ok(())
}

#[test]
fn restrict_ip_and_two_factor_bypass() -> Result<()> {
    let reg = registry()?;
    let mut store = setup(&reg)?;
    let token = format!("token {KEY}:{SECRET}");
    store::set_value(
        &mut *store,
        "User",
        USER,
        &[("restrict_ip", Value::from("10.0.0.0/8, 2001:db8::/32"))],
    )?;
    assert_eq!(login(&mut *store, &reg, Some(&token), Some("10.1.2.3"))?, USER);
    assert_eq!(login(&mut *store, &reg, Some(&token), Some("2001:db8::7"))?, USER);
    let denied = login(&mut *store, &reg, Some(&token), Some("8.8.8.8"));
    assert!(
        matches!(&denied, Err(Error::Authentication(m)) if m == "Access not allowed from this IP Address: 8.8.8.8"),
        "{denied:?}"
    );
    assert!(
        login(&mut *store, &reg, Some(&token), None).is_err(),
        "tanpa IP dianggap 127.0.0.1"
    );

    let mut admin = Ctx::new(&mut *store, &reg, "Administrator");
    single::set_value(
        &mut admin,
        "System Settings",
        &[("enable_two_factor_auth", Value::from(1))],
    )?;
    store::set_value(
        &mut *admin.store,
        "User",
        USER,
        &[("bypass_restrict_ip_check_if_2fa_enabled", Value::from(1))],
    )?;
    assert_eq!(
        login(&mut *store, &reg, Some(&token), Some("8.8.8.8"))?,
        USER,
        "pengecualian per user bila 2FA aktif"
    );

    let mut admin = Ctx::new(&mut *store, &reg, "Administrator");
    single::set_value(
        &mut admin,
        "System Settings",
        &[("enable_two_factor_auth", Value::from(0))],
    )?;
    assert!(login(&mut *store, &reg, Some(&token), Some("8.8.8.8")).is_err());
    let mut admin = Ctx::new(&mut *store, &reg, "Administrator");
    single::set_value(
        &mut admin,
        "System Settings",
        &[("bypass_restrict_ip_check_if_2fa_enabled", Value::from(1))],
    )?;
    assert_eq!(
        login(&mut *store, &reg, Some(&token), Some("8.8.8.8"))?,
        USER,
        "pengecualian global"
    );
    Ok(())
}

#[test]
fn wrong_encryption_key_never_matches() -> Result<()> {
    let reg = registry()?;
    let mut store = setup(&reg)?;
    let mut guest = Ctx::new(&mut *store, &reg, "Guest");
    let other = conf_with_key("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=");
    let token = format!("token {KEY}:{SECRET}");
    let broken = [SiteConfig::default(), conf_with_key("")];

    assert!(rejected(validate_auth(&mut guest, &other, Some(&token), None)));
    for conf in &broken {
        assert!(matches!(
            validate_auth(&mut guest, conf, Some(&token), None),
            Err(Error::Validation { .. })
        ));
    }

    // Dengan hash, Python menjawab 401 tanpa pesan; keadaan konfigurasi tidak boleh terlihat oleh klien anonim.
    guest
        .store
        .set_password_hash("User", USER, "api_secret", SECRET_HASH)?;
    assert!(rejected(validate_auth(&mut guest, &other, Some(&token), None)));
    for conf in &broken {
        assert!(rejected(validate_auth(&mut guest, conf, Some(&token), None)));
    }
    Ok(())
}

#[test]
fn hash_accepts_key_that_is_not_fernet() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    add_api_user(&mut *store, &reg)?;
    // Python: hmac.new(b"bukan-kunci-fernet", SECRET.encode("utf-8"), hashlib.sha256).hexdigest()
    let hash = "20eb40e9f12903b1ce78406d8db88acc5b362229c1a1269704e1e47deee5c62c";
    store.set_password_hash("User", USER, "api_secret", hash)?;

    let conf = conf_with_key("bukan-kunci-fernet");
    let mut guest = Ctx::new(&mut *store, &reg, "Guest");
    let token = format!("token {KEY}:{SECRET}");
    assert_eq!(validate_auth(&mut guest, &conf, Some(&token), None)?, USER);
    let wrong = format!("token {KEY}:salah");
    assert!(rejected(validate_auth(&mut guest, &conf, Some(&wrong), None)));
    Ok(())
}
