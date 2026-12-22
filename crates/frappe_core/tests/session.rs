//! Login password dan sesi (FRM-05-001).

use frappe_core::meta::chrono::NaiveDateTime;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::session::{self, Client, LoginTracker};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Error, Registry, Result, password, store, test_store, users};

fn at(text: &str) -> NaiveDateTime {
    NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S").unwrap_or_default()
}

#[test]
fn login_resume_expiry_and_lockout() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = || at("2026-12-22 10:00:00");
    users::add_user(&mut ctx, "budi@example.com", "Budi", &[])?;
    password::update_password(&mut ctx, "budi@example.com", "rahasia-123")?;
    let mut set = Value::Object(Default::default());
    set["session_expiry"] = json!("01:00");
    set["allow_consecutive_login_attempts"] = json!(2);
    if let Value::Object(set) = set {
        ctx.store.set_singles("System Settings", &set, false)?;
    }
    let tracker = LoginTracker::default();
    let client = Client {
        ip: Some("10.0.0.1"),
        user_agent: Some("tes"),
    };

    let session = session::login(&mut ctx, &tracker, " BUDI@example.com ", "rahasia-123", &client)?;
    assert_eq!(session.user, "budi@example.com");
    assert_eq!(session.expiry_seconds(), 3600);
    assert_eq!(session.sid.len(), 56);
    let stored = ctx.store.session_list("budi@example.com")?;
    assert_eq!(stored.len(), 1);
    assert_eq!(
        stored[0].0,
        session::hash_sid(&session.sid),
        "sid disimpan ter-hash"
    );

    let resumed = session::resume(&mut ctx, &session.sid, &client)?;
    assert_eq!(resumed.map(|s| s.user).as_deref(), Some("budi@example.com"));
    assert!(session::resume(&mut ctx, "tidak-ada", &client)?.is_none());

    // Setelah 30 menit diam, waktu terakhir diperbarui; setelah lewat 1 jam sesi hilang.
    ctx.clock = || at("2026-12-22 10:30:00");
    assert!(session::resume(&mut ctx, &session.sid, &client)?.is_some());
    ctx.clock = || at("2026-12-22 11:20:00");
    assert!(session::resume(&mut ctx, &session.sid, &client)?.is_some());
    ctx.clock = || at("2026-12-22 13:00:00");
    assert!(session::resume(&mut ctx, &session.sid, &client)?.is_none());
    assert!(ctx.store.session_list("budi@example.com")?.is_empty());

    // Password salah tiga kali (batas 2) mengunci, password benar pun ditolak sampai jendela lewat.
    let attempt = |ctx: &mut Ctx<'_>, pwd: &str| -> String {
        match session::login(ctx, &tracker, "budi@example.com", pwd, &client) {
            Ok(_) => "ok".into(),
            Err(e) => e.kind().to_string(),
        }
    };
    for _ in 0..3 {
        assert_eq!(attempt(&mut ctx, "salah"), "AuthenticationError");
    }
    assert_eq!(attempt(&mut ctx, "rahasia-123"), "SecurityException");
    ctx.clock = || at("2026-12-22 13:10:00");
    assert_eq!(attempt(&mut ctx, "rahasia-123"), "ok");

    store::set_value(ctx.store, "User", "budi@example.com", &[("enabled", json!(0))])?;
    assert!(matches!(
        session::login(&mut ctx, &tracker, "budi@example.com", "rahasia-123", &client),
        Err(Error::Authentication(m)) if m == "User disabled or missing"
    ));
    session::clear_sessions(&mut ctx, "budi@example.com")?;
    assert!(ctx.store.session_list("budi@example.com")?.is_empty());
    Ok(())
}
