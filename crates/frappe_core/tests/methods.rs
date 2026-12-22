//! Fungsi whitelist (`frappe.whitelist`, `is_whitelisted`, `execute_cmd`). Port sebagian `TestMethodAPI` dan
//! `TestWhitelistedMethods` di `frappe/tests/test_api.py`, dan `test_typing_validations.py`.

use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::method::{self, Method};
use frappe_core::{Ctx, Error, Registry, Result, Row, Store, defaults, test_store, users};

const USER: &str = "desk@example.com";
const PORTAL: &str = "portal@example.com";

#[derive(Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
struct Greet {
    name: String,
    #[serde(default)]
    ignore_permissions: bool,
}

fn greet(ctx: &mut Ctx<'_>, args: Greet) -> Result<Value> {
    Ok(json!({"hello": args.name, "user": ctx.user, "ignore_permissions": args.ignore_permissions}))
}

fn echo_args(_: &mut Ctx<'_>, args: Row) -> Result<Row> {
    Ok(args)
}

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(frappe_core::CORE_DOCTYPE_JSON)?
        .enforce_website_user_check("shop")
        .whitelist("shop.api.greet", Method::new(greet))
        .whitelist("shop.api.guest", Method::new(echo_args).allow_guest())
        .whitelist("shop.api.raw", Method::new(echo_args).allow_guest().xss_safe())
        .whitelist("shop.api.portal", Method::new(greet).allow_website_user())
        .whitelist("shop.api.read", Method::new(greet).methods(&["GET"]))
        .whitelist("other.api.greet", Method::new(greet));
    Ok(reg)
}

fn setup(reg: &Registry) -> Result<Box<dyn Store>> {
    let mut store = test_store(reg)?;
    let mut admin = Ctx::new(&mut *store, reg, "Administrator");
    users::add_role(&mut admin, "Desk Role", true)?;
    users::add_user(&mut admin, USER, "Desk", &["Desk Role"])?;
    users::add_user(&mut admin, PORTAL, "Portal", &[])?;
    Ok(store)
}

fn form(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

fn denied(r: &Result<Value>) -> String {
    match r {
        Err(Error::PermissionDenied(m)) => m.clone(),
        other => format!("bukan PermissionDenied: {other:?}"),
    }
}

#[test]
fn whitelist_rules_like_frappe() -> Result<()> {
    let reg = registry()?;
    let mut store = setup(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, USER);
    let greet_args = || form(json!({"name": "A", "cmd": "shop.api.greet", "ignore_permissions": 1}));

    let out = method::execute(&mut ctx, "shop.api.greet", "POST", greet_args())?;
    assert_eq!(
        out,
        json!({"hello": "A", "user": USER, "ignore_permissions": false})
    );

    let missing = method::execute(&mut ctx, "shop.api.nope", "GET", Row::new());
    assert!(matches!(missing, Err(Error::Validation { ref message, .. }) if message == "Method not found"));

    assert_eq!(
        method::execute(&mut ctx, "shop.api.read", "QUERY", greet_args())?["hello"],
        json!("A"),
        "GET juga mengizinkan QUERY"
    );
    assert_eq!(
        denied(&method::execute(&mut ctx, "shop.api.read", "POST", greet_args())),
        "Not permitted"
    );

    defaults::set_global(&mut ctx, "disabled_apps", Some("[\"shop\"]"))?;
    let disabled = method::execute(&mut ctx, "shop.api.greet", "GET", greet_args());
    assert!(
        matches!(&disabled, Err(Error::Validation { kind, message })
            if *kind == "AppDisabledError" && message == "App shop is disabled on this site"),
        "{disabled:?}"
    );
    defaults::set_global(&mut ctx, "disabled_apps", None)?;

    ctx.user = PORTAL.into();
    let refused = method::execute(&mut ctx, "shop.api.greet", "GET", greet_args());
    assert_eq!(
        denied(&refused),
        "Function <strong>shop.api.greet</strong> is not available to Website Users."
    );
    method::execute(&mut ctx, "shop.api.portal", "GET", greet_args())?;
    method::execute(&mut ctx, "other.api.greet", "GET", greet_args())?;

    ctx.user = "Guest".into();
    let refused = denied(&method::execute(&mut ctx, "shop.api.greet", "GET", greet_args()));
    assert!(
        refused.ends_with("<div>Function <strong>shop.api.greet</strong> is not whitelisted.</div>"),
        "{refused}"
    );
    let html = || form(json!({"q": "<script>alert(1)</script>", "flags": {"x": 1}}));
    assert_eq!(
        method::execute(&mut ctx, "shop.api.guest", "GET", html())?,
        json!({"q": "&lt;script&gt;alert(1)&lt;/script&gt;"}),
        "argumen Guest disanitasi; flags dibuang"
    );
    assert_eq!(
        method::execute(&mut ctx, "shop.api.raw", "GET", html())?,
        json!({"q": "<script>alert(1)</script>"}),
        "xss_safe"
    );
    Ok(())
}

/// `sync_database`: hasil disimpan bila `commit` atau `ctx.commit`; error selalu dibatalkan.
#[test]
fn request_transaction_commits_only_when_asked() -> Result<()> {
    let reg = registry()?;
    let mut store = setup(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    let set = |ctx: &mut Ctx<'_>, key: &str| defaults::set_global(ctx, key, Some("1"));

    ctx.transaction_with(false, |ctx| set(ctx, "from_get"))?;
    ctx.transaction_with(true, |ctx| set(ctx, "from_post"))?;
    ctx.transaction_with(false, |ctx| {
        ctx.commit = true;
        set(ctx, "flags_commit")
    })?;
    ctx.commit = false;
    let failed = ctx.transaction_with(true, |ctx| {
        set(ctx, "failed")?;
        Err::<(), _>(Error::validation("gagal"))
    });
    assert!(failed.is_err());

    let saved = |ctx: &mut Ctx<'_>, key: &str| defaults::get_global(ctx, key).map(|v| v.is_some());
    assert!(!saved(&mut ctx, "from_get")?, "GET dibatalkan");
    assert!(saved(&mut ctx, "from_post")?);
    assert!(saved(&mut ctx, "flags_commit")?, "frappe.flags.commit");
    assert!(!saved(&mut ctx, "failed")?);
    Ok(())
}
