//! `safe_eval` dan template Jinja sederhana. Nilai harapan sama dengan Python 3 / Jinja2 untuk masukan itu.

use frappe_core::meta::serde_json::{Value, json};
use frappe_core::{
    CORE_DOCTYPE_JSON, Ctx, Error, Registry, Result, Row, safe_eval, template, test_store, users,
};

fn form(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

fn context() -> Row {
    form(json!({
        "doc": {
            "doctype": "Issue", "priority": "High", "total": 1250.5, "qty": 3, "customer": null,
            "items": [{"item_code": "A", "qty": 1, "amount": 10.0}, {"item_code": "B", "qty": 4, "amount": 2.5}],
        },
        "name": "Budi",
    }))
}

#[test]
fn expressions_follow_python() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    users::add_user(&mut ctx, "ana@example.com", "Ana", &[])?;
    let locals = context();
    let cases = [
        ("doc.priority == 'High' and doc.total > 1000", json!(true)),
        ("doc.priority in ('Low', \"Medium\")", json!(false)),
        ("doc.customer is None or doc.customer == 'X'", json!(true)),
        ("not doc.customer", json!(true)),
        ("doc.get('missing', 7) + doc['qty'] * 2", json!(13)),
        ("1 < doc.qty <= 3", json!(true)),
        ("-7 // 2", json!(-4)),
        ("-7 % 2", json!(1)),
        ("7 / 2", json!(3.5)),
        ("2 ** 10", json!(1024)),
        ("'a' + 'b' * 3", json!("abbb")),
        ("any(d.item_code == 'B' for d in doc.items)", json!(true)),
        ("sum([d.qty for d in doc.items if d.qty > 1])", json!(4)),
        ("len(doc.items) if doc.items else 0", json!(2)),
        (
            "doc.doctype == 'Issue' and name.lower().startswith('bu')",
            json!(true),
        ),
        ("max(doc.qty, 10) + min([4, 2])", json!(12)),
        ("round(2.5) + round(3.5)", json!(6)),
        ("flt('1,250.75', 1)", json!(1250.8)),
        ("cint('42') + int(3.9)", json!(45)),
        ("date_diff('2026-03-01', '2026-02-01')", json!(28)),
        ("frappe.utils.add_days('2026-12-31', 1)", json!("2027-01-01")),
        (
            "frappe.db.get_value('User', 'ana@example.com', 'first_name')",
            json!("Ana"),
        ),
        ("frappe.db.exists('User', 'tidak@ada')", Value::Null),
    ];
    for (expression, expected) in cases {
        assert_eq!(
            safe_eval::eval(&mut ctx, expression, &locals)?,
            expected,
            "{expression}"
        );
    }
    for (expression, kind) in [
        ("unknown > 1", "NameError"),
        ("1 / 0", "ZeroDivisionError"),
        ("doc.customer > 1", "SyntaxError"),
        ("doc.__class__", "SyntaxError"),
        ("lambda: 1", "SyntaxError"),
        ("open('x')", "NameError"),
        ("1 +", "SyntaxError"),
    ] {
        let out: Result<Value> = safe_eval::eval(&mut ctx, expression, &locals);
        let found = out.as_ref().err().map(Error::kind).map(str::to_string);
        assert_eq!(found.as_deref(), Some(kind), "{expression}: {out:?}");
    }
    assert!(safe_eval::check("a == 1 and b").is_ok());
    assert!(safe_eval::check("a ==").is_err());
    Ok(())
}

#[test]
fn templates_follow_jinja() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    let locals = context();
    let cases = [
        ("Halo {{ name }}{# komentar #}!", "Halo Budi!"),
        (
            "{{ doc.total }} {{ doc.customer }} [{{ tidak_ada }}]",
            "1250.5 None []",
        ),
        (
            "{{ doc.customer or 'umum' }} {{ tidak_ada|default('-') }}",
            "umum -",
        ),
        (
            "{% if doc.qty > 5 %}besar{% elif doc.qty > 2 %}sedang{% else %}kecil{% endif %}",
            "sedang",
        ),
        (
            "{% for d in doc.items %}{{ loop.index }}.{{ d.item_code }}{% if not loop.last %}, {% endif %}{% endfor %}",
            "1.A, 2.B",
        ),
        (
            "<ul>\n  {%- for d in doc.items %}\n  <li>{{ d.qty }}</li>\n  {%- endfor %}\n</ul>\n",
            "<ul>\n  <li>1</li>\n  <li>4</li>\n</ul>",
        ),
        ("{% for x in [] %}x{% else %}kosong{% endfor %}", "kosong"),
        (
            "{% set n = doc.items|length %}{{ n }} {{ doc.items|sum(attribute='amount') }}",
            "2 12.5",
        ),
        (
            "{{ doc.items|map(attribute='item_code')|join(', ')|lower }}",
            "a, b",
        ),
        ("{{ '<b>'|e }} {{ 'ab' ~ 1 }}", "&lt;b&gt; ab1"),
        ("{% raw %}{{ x }}{% endraw %}", "{{ x }}"),
        ("{{ '}}' }}", "}}"),
    ];
    for (source, expected) in cases {
        assert_eq!(template::render(&mut ctx, source, &locals)?, expected, "{source}");
    }
    for source in [
        "{% if %}",
        "{% for x %}{% endfor %}",
        "{{ a ",
        "{% include 'x' %}",
        "{% if 1 %}",
    ] {
        assert!(template::validate(source).is_err(), "{source}");
    }
    Ok(())
}
