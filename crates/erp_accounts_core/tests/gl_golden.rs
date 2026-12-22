//! Gabung baris, balik nilai negatif, dan penyeimbangan GL dibandingkan dengan `general_ledger.py` asli
//! (`tools/golden/general_ledger.py`). `GL_GOLDEN=<file>` untuk jumlah kasus lebih besar.

use erp_accounts_core::GlEntry;
use erp_accounts_core::general_ledger::{Posting, balance_gl_map, process_gl_map};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, test_store};

fn num(v: &Value) -> Decimal {
    let value: f64 = v.as_str().and_then(|s| s.parse().ok()).expect("angka");
    format!("{value:.9}")
        .parse::<Decimal>()
        .expect("desimal")
        .normalize()
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

fn posting(voucher_type: &str, v: &Value) -> Posting {
    let value = |i: usize| num(&v["values"][i]);
    Posting {
        entry: GlEntry {
            account: Some(text(&v["account"])),
            cost_center: Some(text(&v["cost_center"])),
            voucher_type: Some(voucher_type.into()),
            voucher_no: Some("V".into()),
            company: Some("_C".into()),
            is_opening: Some("No".into()),
            transaction_currency: Some("IDR".into()),
            debit: value(0),
            credit: value(1),
            debit_in_account_currency: value(2),
            credit_in_account_currency: value(3),
            debit_in_transaction_currency: value(4),
            credit_in_transaction_currency: value(5),
            ..GlEntry::default()
        },
        post_net_value: v["net"] == true,
        skip_merge: v["skip"] == true,
    }
}

fn got(map: &[Posting]) -> Vec<(String, String, Vec<Decimal>)> {
    map.iter()
        .map(|p| {
            let e = &p.entry;
            let values = [
                e.debit,
                e.credit,
                e.debit_in_account_currency,
                e.credit_in_account_currency,
                e.debit_in_transaction_currency,
                e.credit_in_transaction_currency,
            ];
            (
                e.account.clone().unwrap_or_default(),
                e.cost_center.clone().unwrap_or_default(),
                values.iter().map(|d| d.round_dp(9).normalize()).collect(),
            )
        })
        .collect()
}

fn expected(v: &Value) -> Vec<(String, String, Vec<Decimal>)> {
    v.as_array()
        .expect("baris")
        .iter()
        .map(|r| {
            let values = r["values"].as_array().expect("nilai").iter().map(num).collect();
            (text(&r["account"]), text(&r["cost_center"]), values)
        })
        .collect()
}

#[test]
fn matches_python_general_ledger() -> Result<()> {
    let data = match std::env::var("GL_GOLDEN") {
        Ok(path) => std::fs::read_to_string(path).expect("file golden"),
        Err(_) => include_str!("golden/general_ledger.json").to_string(),
    };
    let cases: Vec<Value> = serde_json::from_str(&data)?;
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    let company: Row = serde_json::from_value(json!({"name": "_C", "company_name": "_C", "abbr": "C",
        "default_currency": "IDR", "round_off_account": "Bulat - C", "round_off_cost_center": "Utama - C",
        "docstatus": 0}))?;
    ctx.store.insert("Company", company)?;

    for (i, case) in cases.iter().enumerate() {
        let voucher_type = text(&case["voucher_type"]);
        let input = case["input"].as_array().expect("input");
        let lines = input.iter().map(|v| posting(&voucher_type, v)).collect();
        let mut map = process_gl_map(&mut ctx, lines, case["merge"] == true)?;
        assert_eq!(got(&map), expected(&case["processed"]), "kasus {i}: {case}");
        if case.get("balanced").is_none() && case.get("error").is_none() {
            continue;
        }
        match balance_gl_map(&mut ctx, &mut map) {
            Ok(()) => assert_eq!(got(&map), expected(&case["balanced"]), "kasus {i}: {case}"),
            Err(e) => {
                let message = text(&case["error"]);
                let start = message.split(" Difference is").next().unwrap_or("");
                assert!(
                    !start.is_empty() && e.to_string().starts_with(start),
                    "kasus {i}: {e} vs {message}"
                );
            }
        }
    }
    Ok(())
}
