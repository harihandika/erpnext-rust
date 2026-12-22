//! Golden test format angka dan terbilang terhadap kode Python asli (`tools/golden/money.py`).

use std::str::FromStr;

use frappe_core::format::{
    CurrencyStyle, MoneyWords, NumberFormat, fmt_money, format_money, in_words, money_in_words, words_for,
};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, store, test_store};

fn decimal(v: &Value) -> Decimal {
    let text = v.to_string();
    Decimal::from_str(&text)
        .or_else(|_| Decimal::from_scientific(&text))
        .unwrap_or_default()
}

fn golden() -> Value {
    serde_json::from_str(include_str!("golden/money.json")).unwrap_or_default()
}

fn style(currencies: &Value, code: &str) -> CurrencyStyle {
    let c = &currencies[code];
    CurrencyStyle {
        symbol: c["symbol"].as_str().unwrap_or_default().into(),
        symbol_on_right: c["symbol_on_right"] == json!(1),
        fraction_units: c["fraction_units"].as_i64().unwrap_or(100),
    }
}

#[test]
fn in_words_matches_num2words() {
    let mut count = 0;
    for line in include_str!("golden/in_words.tsv").lines() {
        let mut parts = line.split('\t');
        let n: u64 = parts.next().and_then(|p| p.parse().ok()).unwrap_or_default();
        assert_eq!(Some(in_words(n, true).as_str()), parts.next(), "{n} (en)");
        assert_eq!(Some(in_words(n, false).as_str()), parts.next(), "{n} (en_IN)");
        count += 1;
    }
    assert!(count > 100);
}

#[test]
fn fmt_money_and_money_in_words_match_python() {
    let golden = golden();
    let currencies = &golden["currencies"];
    let mut failures = Vec::new();
    let cases = golden["fmt_money"].as_array().cloned().unwrap_or_default();
    assert!(cases.len() > 500);
    for case in cases {
        let amount = decimal(&case[0]);
        let precision = case[1].as_u64().and_then(|p| u32::try_from(p).ok());
        let currency = case[2].as_str().map(|c| style(currencies, c));
        let format = NumberFormat::parse(case[3].as_str().unwrap_or_default());
        let got = format_money(amount, precision, format, currency.as_ref());
        // Bug Python yang sengaja tidak ditiru: nilai < 1e-4 tercetak dalam notasi ilmiah, mis. "4e -05,00004".
        if case[4]
            .as_str()
            .is_some_and(|p| p.contains("e-") || p.contains("e -") || p.contains("e.-"))
        {
            assert!(!got.contains('e'), "{case} -> {got}");
            continue;
        }
        if Some(got.as_str()) != case[4].as_str() {
            failures.push(format!("{case} -> {got}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{}: {:?}",
        failures.len(),
        &failures[..failures.len().min(15)]
    );

    for case in golden["money_in_words"].as_array().cloned().unwrap_or_default() {
        let code = case[1].as_str().unwrap_or_default();
        let c = &currencies[code];
        let words = MoneyWords {
            main: code,
            fraction: c["fraction"].as_str().unwrap_or_default(),
            fraction_units: c["fraction_units"].as_i64().unwrap_or(0),
        };
        let got = words_for(decimal(&case[0]), words, case[2] != json!("#,##,###.##"));
        assert_eq!(Some(got.as_str()), case[3].as_str(), "{case}");
    }
}

#[test]
fn site_settings_and_currency_master() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    let row = json!({"name": "IDR", "currency_name": "IDR", "symbol": "Rp", "fraction": "Sen",
        "fraction_units": 100, "docstatus": 0, "idx": 0});
    ctx.store
        .insert("Currency", row.as_object().cloned().unwrap_or_default())?;
    ctx.number_format = "#.###,##".into();
    let amount = Decimal::new(123_456_750, 2);
    assert_eq!(fmt_money(&mut ctx, amount, None, Some("IDR"))?, "Rp 1.234.567,50");
    assert_eq!(fmt_money(&mut ctx, amount, Some(0), None)?, "1.234.568");
    assert_eq!(
        money_in_words(&mut ctx, amount, Some("IDR"))?,
        "IDR One Million, Two Hundred And Thirty Four Thousand, Five Hundred And Sixty Seven and Fifty Sen only."
    );
    frappe_core::defaults::set_global(&mut ctx, "hide_currency_symbol", Some("1"))?;
    assert_eq!(fmt_money(&mut ctx, amount, None, Some("IDR"))?, "1.234.567,50");
    assert!(store::get(ctx.store, "Currency", "IDR")?.is_some());
    Ok(())
}
