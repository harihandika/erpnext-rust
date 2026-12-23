//! Fungsi whitelist mesin transaksi (TRX-09-011, TRX-09-012) lewat `/api/method` (`method::execute`).

use erp_transactions::api::{
    GET_PERIOD_DATE_RANGES, GET_ROUND_OFF_APPLICABLE_ACCOUNTS, GET_ROUNDING_TAX_SETTINGS,
};
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, method, single, test_store};

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_transactions::register(&mut reg);
    Ok(reg)
}

fn call(ctx: &mut Ctx<'_>, path: &str, args: Value) -> Result<Value> {
    let args: Row = args.as_object().cloned().unwrap_or_default();
    method::execute(ctx, path, "GET", args)
}

#[test]
fn whitelisted_methods() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    for (name, start, end) in [
        ("2026", "2026-01-01", "2026-12-31"),
        ("2026-27", "2026-07-01", "2027-03-31"),
    ] {
        let year = json!({"name": name, "year": name, "year_start_date": start, "year_end_date": end,
            "disabled": 0, "docstatus": 0});
        ctx.store
            .insert("Fiscal Year", year.as_object().cloned().unwrap_or_default())?;
    }

    let ranges = call(
        &mut ctx,
        GET_PERIOD_DATE_RANGES,
        json!({"period": "Quarterly", "fiscal_year": "2026"}),
    )?;
    assert_eq!(
        ranges,
        json!([
            ["2026-01-01", "2026-03-31"],
            ["2026-04-01", "2026-06-30"],
            ["2026-07-01", "2026-09-30"],
            ["2026-10-01", "2026-12-31"]
        ])
    );
    // tahun buku pendek: periode terakhir berhenti di akhir tahun
    let ranges = call(
        &mut ctx,
        GET_PERIOD_DATE_RANGES,
        json!({"period": "Half-Yearly", "fiscal_year": "2026-27"}),
    )?;
    assert_eq!(
        ranges,
        json!([["2026-07-01", "2026-12-31"], ["2027-01-01", "2027-03-31"]])
    );
    let monthly = call(
        &mut ctx,
        GET_PERIOD_DATE_RANGES,
        json!({"period": "Monthly", "fiscal_year": "2026"}),
    )?;
    assert_eq!(monthly.as_array().map(Vec::len), Some(12));
    assert_eq!(monthly[1], json!(["2026-02-01", "2026-02-28"]));
    for args in [
        json!({"period": "Weekly", "fiscal_year": "2026"}),
        json!({"period": "Monthly", "fiscal_year": "1999"}),
        json!({"period": "Monthly", "year_start_date": "2026-01-01"}),
    ] {
        assert!(call(&mut ctx, GET_PERIOD_DATE_RANGES, args).is_err());
    }

    single::set_value(&mut ctx, "Accounts Settings", &[("round_row_wise_tax", json!(1))])?;
    assert_eq!(call(&mut ctx, GET_ROUNDING_TAX_SETTINGS, json!({}))?, json!(1));
    let accounts = json!({"company": "_C", "account_list": ["PPN"]});
    assert_eq!(
        call(&mut ctx, GET_ROUND_OFF_APPLICABLE_ACCOUNTS, accounts)?,
        Value::Null
    );

    // harus login
    ctx.user = "Guest".to_string();
    assert!(call(&mut ctx, GET_ROUNDING_TAX_SETTINGS, json!({})).is_err());
    Ok(())
}
