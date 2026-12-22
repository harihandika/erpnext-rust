//! FRM-09-004: impor dan ekspor CSV dengan baris anak, permission, dan kegagalan per dokumen.

use frappe_core::data_exchange::{export, import, parse_csv};
use frappe_core::query::Filter;
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, test_store};

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    Ok(reg)
}

#[test]
fn parses_quotes_and_newlines() -> Result<()> {
    let rows = parse_csv("\u{feff}a,b\r\n\"1,2\",\"dua\r\nbaris \"\"ya\"\"\"\r\n\r\n3,\n")?;
    assert_eq!(
        rows,
        [vec!["a", "b"], vec!["1,2", "dua\r\nbaris \"ya\""], vec!["3", ""]]
    );
    assert!(parse_csv("\"a").is_err());
    Ok(())
}

#[test]
fn import_then_export_contacts() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    let csv = "First Name,Last Name,Email ID (Email IDs),Is Primary (Email IDs)\n\
        Budi,Santoso,budi@example.com,1\n\
        ,,budi2@example.com,0\n\
        '=1+1,,bukan-email,1\n\
        Sari,,sari@example.com,1\n";
    let results = import(&mut ctx, "Contact", csv)?;
    let names: Vec<(usize, bool)> = results.iter().map(|r| (r.row, r.result.is_ok())).collect();
    assert_eq!(names, [(2, true), (4, false), (5, true)], "{results:?}");

    let out = export(
        &mut ctx,
        "Contact",
        &["first_name", "email_ids.email_id"],
        vec![Filter::eq("first_name", "Budi")],
    )?;
    let rows = parse_csv(&out)?;
    assert_eq!(rows[0], ["ID", "First Name", "Email ID (Email IDs)"]);
    assert_eq!(rows.len(), 3);
    assert_eq!(
        (rows[1][1].as_str(), rows[1][2].as_str()),
        ("Budi", "budi@example.com")
    );
    assert_eq!(
        (rows[2][1].as_str(), rows[2][2].as_str()),
        ("", "budi2@example.com")
    );

    let unknown = import(&mut ctx, "Contact", "Tidak Ada\n1\n").expect_err("kolom tidak dikenal");
    assert_eq!(unknown.to_string(), "Unknown column Tidak Ada for Contact");
    ctx.user = "Guest".into();
    let denied = export(&mut ctx, "Contact", &[], Vec::new()).expect_err("tanpa izin");
    assert!(denied.to_string().contains("not allowed to export"), "{denied}");
    assert!(import(&mut ctx, "Contact", csv).is_err());
    Ok(())
}
