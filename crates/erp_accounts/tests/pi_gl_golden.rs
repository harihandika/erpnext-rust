//! Peta GL Purchase Invoice dibandingkan dengan composer Python asli (`tools/golden/purchase_invoice_gl.py`),
//! termasuk multi mata uang. `PI_GL_GOLDEN=<file>` untuk jumlah kasus lebih besar.

use erp_accounts::PurchaseInvoice;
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

fn invoice(case: &Value) -> Result<PurchaseInvoice> {
    let doc = &case["doc"];
    let mut value = json!({"name": "PI-1", "company": "_C", "supplier": "PT", "posting_date": "2026-06-15",
        "currency": doc["currency"], "conversion_rate": num(&json!(doc["conversion_rate"])),
        "credit_to": doc["credit_to"], "party_account_currency": doc["party_account_currency"],
        "cost_center": "Pusat", "against_expense_account": "Beban"});
    for field in [
        "grand_total",
        "base_grand_total",
        "rounded_total",
        "base_rounded_total",
        "rounding_adjustment",
        "base_rounding_adjustment",
    ] {
        value[field] = serde_json::to_value(num(&doc[field]))?;
    }
    value["items"] = case["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|i| {
            json!({"net_amount": num(&i["net_amount"]), "base_net_amount": num(&i["base_net_amount"]),
                "expense_account": i["account"], "cost_center": "Pusat"})
        })
        .collect();
    value["taxes"] = case["taxes"]
        .as_array()
        .expect("taxes")
        .iter()
        .map(|t| {
            json!({"tax_amount_after_discount_amount": num(&t["amount"]),
                "base_tax_amount_after_discount_amount": num(&t["base"]), "account_head": t["account"],
                "cost_center": "Pusat", "add_deduct_tax": t["add_deduct"], "category": "Total"})
        })
        .collect();
    Ok(serde_json::from_value(value)?)
}

#[test]
fn matches_python_purchase_invoice_composer() -> Result<()> {
    let data = match std::env::var("PI_GL_GOLDEN") {
        Ok(path) => std::fs::read_to_string(path).expect("file golden"),
        Err(_) => include_str!("golden/purchase_invoice_gl.json").to_string(),
    };
    let cases: Vec<Value> = serde_json::from_str(&data)?;
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_accounts::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    let row = |v: Value| -> Result<Row> { Ok(serde_json::from_value(v)?) };
    ctx.store.insert(
        "Company",
        row(
            json!({"name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR",
            "round_off_account": "Bulat", "round_off_cost_center": "Pusat", "docstatus": 0}),
        )?,
    )?;
    ctx.store.insert(
        "Fiscal Year",
        row(
            json!({"name": "2026", "year_start_date": "2026-01-01", "year_end_date": "2026-12-31",
            "disabled": 0, "docstatus": 0}),
        )?,
    )?;
    for (name, currency) in [
        ("Hutang IDR", "IDR"),
        ("Hutang USD", "USD"),
        ("Beban IDR", "IDR"),
        ("Beban USD", "USD"),
        ("PPN IDR", "IDR"),
        ("PPN USD", "USD"),
        ("Bulat", "IDR"),
    ] {
        ctx.store.insert(
            "Account",
            row(
                json!({"name": name, "company": "_C", "account_currency": currency, "docstatus": 0,
                "lft": 0, "rgt": 0}),
            )?,
        )?;
    }

    for (i, case) in cases.iter().enumerate() {
        let got: Vec<(String, String, String, Vec<Decimal>)> = invoice(case)?
            .gl_map(&mut ctx)?
            .into_iter()
            .map(|p| {
                let e = p.entry;
                let values = [
                    e.debit,
                    e.credit,
                    e.debit_in_account_currency,
                    e.credit_in_account_currency,
                    e.debit_in_transaction_currency,
                    e.credit_in_transaction_currency,
                ];
                (
                    e.account.unwrap_or_default(),
                    e.account_currency.unwrap_or_default(),
                    e.against_voucher.unwrap_or_default(),
                    values.to_vec(),
                )
            })
            .collect();
        // Python menulis nilai bertanda (mis. kredit negatif untuk pajak negatif); Rust memindahkannya ke sisi
        // lawan. Keduanya sama setelah `toggle_debit_credit_if_negative`, jadi dibandingkan sebagai netto.
        let round = |d: Decimal| d.round_dp(4).normalize(); // `repr` float Python vs desimal
        let net = |v: &[Decimal]| vec![round(v[0] - v[1]), round(v[2] - v[3]), round(v[4] - v[5])];
        let got: Vec<_> = got.into_iter().map(|(a, c, av, v)| (a, c, av, net(&v))).collect();
        let expected: Vec<_> = case["lines"]
            .as_array()
            .expect("lines")
            .iter()
            .map(|l| {
                let values: Vec<Decimal> = (3..9).map(|k| num(&l[k])).collect();
                (text(&l[0]), text(&l[1]), text(&l[2]), net(&values))
            })
            .collect();
        assert_eq!(got, expected, "kasus {i}: {case}");
    }
    Ok(())
}
