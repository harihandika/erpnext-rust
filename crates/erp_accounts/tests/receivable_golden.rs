//! Accounts Receivable dibandingkan dengan `ReceivablePayableReport` Python asli
//! (`tools/golden/receivable_report.py`): saldo per voucher, retur, payment terms, future payments, umur, dan group
//! by party. `AR_GOLDEN=<file>` untuk jumlah kasus lebih besar.

use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::report;
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, test_store};

const KEYS: [&str; 12] = [
    "invoiced",
    "paid",
    "credit_note",
    "outstanding",
    "range0",
    "range1",
    "range2",
    "range3",
    "range4",
    "range5",
    "future_amount",
    "remaining_balance",
];

/// (pihak, voucher, due date, nilai dalam sen).
type Line = (String, String, String, Vec<i64>);

fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

#[allow(clippy::cast_possible_truncation)]
fn cents(v: Option<&Value>) -> i64 {
    (v.and_then(Value::as_f64).unwrap_or(0.0) * 100.0).round() as i64
}

fn row(v: Value) -> Result<Row> {
    Ok(serde_json::from_value(v)?)
}

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_accounts::register(&mut reg)?;
    Ok(reg)
}

/// Data satu kasus; company dan nama voucher diberi awalan nomor kasus agar satu store dipakai bersama.
fn load(ctx: &mut Ctx<'_>, index: usize, case: &Value) -> Result<()> {
    let company = format!("_C{index}");
    let account = format!("Piutang - C{index}");
    let of = |v: &Value| match v.as_str() {
        Some(name) => Value::from(format!("{index}:{name}")),
        None => Value::Null,
    };
    ctx.store.insert(
        "Company",
        row(
            json!({"name": company, "company_name": company, "abbr": format!("C{index}"),
            "default_currency": "IDR", "docstatus": 0}),
        )?,
    )?;
    ctx.store.insert(
        "Account",
        row(
            json!({"name": account, "account_name": "Piutang", "company": company, "is_group": 0,
            "account_type": "Receivable", "account_currency": "IDR", "docstatus": 0}),
        )?,
    )?;
    let empty = Vec::new();
    for v in case["invoices"].as_array().unwrap_or(&empty) {
        ctx.store.insert(
            "Sales Invoice",
            row(json!({"name": of(&v["name"]), "company": company, "docstatus": 1, "customer": v["customer"],
                "posting_date": v["posting_date"], "due_date": v["due_date"], "is_return": v["is_return"],
                "return_against": of(&v["return_against"]), "currency": "IDR", "party_account_currency": "IDR",
                "conversion_rate": 1, "update_outstanding_for_self": 0}))?,
        )?;
    }
    if let Some(schedules) = case["schedules"].as_object() {
        for (invoice, rows) in schedules {
            for (i, d) in rows.as_array().unwrap_or(&empty).iter().enumerate() {
                ctx.store.insert(
                    "Payment Schedule",
                    row(json!({"name": format!("{index}:{invoice}-{i}"), "idx": i + 1,
                        "parent": format!("{index}:{invoice}"), "parenttype": "Sales Invoice",
                        "parentfield": "payment_schedule", "docstatus": 1, "due_date": d["due_date"],
                        "payment_term": d["payment_term"], "payment_amount": d["payment_amount"],
                        "base_payment_amount": d["base_payment_amount"], "paid_amount": 0,
                        "base_paid_amount": 0, "discounted_amount": 0}))?,
                )?;
            }
        }
    }
    for (i, e) in case["ledger"].as_array().unwrap_or(&empty).iter().enumerate() {
        let mut entry = e.clone();
        entry["name"] = json!(format!("{index}:PLE-{i:04}"));
        entry["company"] = json!(company);
        entry["account"] = json!(account);
        entry["voucher_no"] = of(&e["voucher_no"]);
        entry["against_voucher_no"] = of(&e["against_voucher_no"]);
        entry["delinked"] = json!(0);
        entry["docstatus"] = json!(1);
        ctx.store.insert("Payment Ledger Entry", row(entry)?)?;
    }
    for p in case["payments"].as_array().unwrap_or(&empty) {
        let name = format!("{index}:{}", text(&p["name"]));
        ctx.store.insert(
            "Payment Entry",
            row(
                json!({"name": name, "company": company, "docstatus": 1, "payment_type": "Receive",
                "party_type": "Customer", "party": p["party"], "posting_date": p["posting_date"],
                "reference_no": p["reference_no"], "source_exchange_rate": 1, "target_exchange_rate": 1}),
            )?,
        )?;
        ctx.store.insert(
            "Payment Entry Reference",
            row(
                json!({"name": format!("{name}-ref"), "parent": name, "parenttype": "Payment Entry",
                "parentfield": "references", "docstatus": 1, "reference_doctype": "Sales Invoice",
                "reference_name": of(&p["invoice"]), "allocated_amount": p["amount"]}),
            )?,
        )?;
    }
    Ok(())
}

#[test]
fn matches_python_receivable_report() -> Result<()> {
    let data = match std::env::var("AR_GOLDEN") {
        Ok(path) => std::fs::read_to_string(path).expect("file golden"),
        Err(_) => include_str!("golden/receivable_report.json").to_string(),
    };
    let cases: Vec<Value> = serde_json::from_str(&data)?;
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = || {
        NaiveDate::from_ymd_opt(2026, 12, 22)
            .and_then(|d| d.and_hms_opt(8, 0, 0))
            .unwrap_or_default()
    };
    for (index, case) in cases.iter().enumerate() {
        load(&mut ctx, index, case)?;
        let mut filters = row(case["filters"].clone())?;
        filters.insert("company".into(), Value::from(format!("_C{index}")));
        let prefix = format!("{index}:");
        let out = report::run(&mut ctx, "Accounts Receivable", &filters)?;
        let mut found: Vec<Line> = out
            .result
            .iter()
            .filter(|r| !r.get("party").map(text).unwrap_or_default().is_empty())
            .map(|r| {
                let get = |k: &str| r.get(k).map(text).unwrap_or_default();
                let due = if cents(r.get("invoiced")) == 0 {
                    String::new()
                } else {
                    get("due_date")
                };
                let values = KEYS.iter().map(|k| cents(r.get(*k))).collect();
                let voucher = get("voucher_no").replace(&prefix, "");
                (get("party"), voucher, due, values)
            })
            .collect();
        found.sort();
        let empty = Vec::new();
        let mut expected: Vec<Line> = case["expected"]
            .as_array()
            .unwrap_or(&empty)
            .iter()
            .map(|r| {
                let values = r[3]
                    .as_array()
                    .unwrap_or(&empty)
                    .iter()
                    .map(|v| cents(Some(v)))
                    .collect();
                (text(&r[0]), text(&r[1]), text(&r[2]), values)
            })
            .collect();
        expected.sort();
        assert_eq!(found, expected, "kasus {index}: {}", case["filters"]);
    }
    Ok(())
}
