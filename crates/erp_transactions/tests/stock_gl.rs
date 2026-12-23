//! Differential test `stock_gl::compose` terhadap `base_stock_gl_composer.py` asli, ditambah skenario posting
//! dan pembalikan GL.
//!
//! `golden/stock_gl.json` dibuat oleh `tools/golden/stock_gl.py`.

use erp_accounts_core::general_ledger::Posting;
use erp_transactions::stock_gl::{GlOptions, InventoryAccounts, compose, make_gl_entries};
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, single, test_store};

const COMPANY: &str = "_C";

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    // child table "Company Restriction" milik Item ada di erp_party
    erp_party::register(&mut reg)?;
    reg.load_json(
        &[r#"{"name": "Stock Entry", "module": "Test", "autoname": "Prompt",
        "is_submittable": 1, "fields": [{"fieldname": "company", "fieldtype": "Data"}]}"#],
    )?;
    Ok(reg)
}

macro_rules! setup {
    ($ctx:ident) => {
        let reg = registry()?;
        let mut store = test_store(&reg)?;
        let mut $ctx = Ctx::new(&mut *store, &reg, "Administrator");
        $ctx.clock = || {
            NaiveDate::from_ymd_opt(2026, 12, 23)
                .and_then(|d| d.and_hms_opt(8, 0, 0))
                .unwrap_or_default()
        };
    };
}

fn row(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

fn insert(ctx: &mut Ctx<'_>, doctype: &str, v: Value) -> Result<()> {
    let mut r = row(v);
    r.entry("docstatus").or_insert(Value::from(0));
    ctx.store.insert(doctype, r)
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[][..], Vec::as_slice)
}

fn entries(v: &Value) -> impl Iterator<Item = (&String, &Value)> {
    v.as_object().into_iter().flatten()
}

fn account(ctx: &mut Ctx<'_>, name: &str, currency: &str, report_type: &str, kind: &str) -> Result<()> {
    insert(
        ctx,
        "Account",
        json!({"name": name, "account_name": name, "company": COMPANY, "account_currency": currency,
            "report_type": report_type, "account_type": kind, "is_group": 0, "disabled": 0}),
    )
}

fn fixed_masters(ctx: &mut Ctx<'_>) -> Result<()> {
    insert(
        ctx,
        "Fiscal Year",
        json!({"name": "2026", "year": "2026", "year_start_date": "2026-01-01", "year_end_date": "2026-12-31",
            "disabled": 0}),
    )?;
    for group in ["G1", "G2"] {
        insert(
            ctx,
            "Item Group",
            json!({"name": group, "item_group_name": group, "is_group": 0}),
        )?;
    }
    insert(ctx, "Brand", json!({"name": "B1", "brand": "B1"}))
}

fn item(ctx: &mut Ctx<'_>, code: &str, group: &Value, brand: &Value, stock: &Value) -> Result<()> {
    insert(
        ctx,
        "Item",
        json!({"name": code, "item_code": code, "item_name": code, "item_group": group, "brand": brand,
            "stock_uom": "Nos", "is_stock_item": stock, "has_variants": 0, "disabled": 0}),
    )
}

/// Master satu dunia golden.
fn load_world(ctx: &mut Ctx<'_>, golden: &Value, world: &Value) -> Result<()> {
    for doctype in ["Company", "Account", "Warehouse", "Item Default"] {
        ctx.store.delete(doctype, &[])?;
    }
    let mut company = world["company"].clone();
    company["name"] = Value::from(COMPANY);
    company["company_name"] = Value::from(COMPANY);
    company["abbr"] = Value::from("C");
    insert(ctx, "Company", company)?;
    for name in list(&world["stock_accounts"]) {
        let name = name.as_str().unwrap_or("");
        let currency = golden["stock_accounts"][name].as_str().unwrap_or("");
        account(ctx, name, currency, "Balance Sheet", "Stock")?;
    }
    for (name, v) in entries(&golden["other_accounts"]) {
        let currency = v[0].as_str().unwrap_or("");
        account(ctx, name, currency, v[1].as_str().unwrap_or(""), "")?;
    }
    for (name, v) in entries(&golden["warehouses"]) {
        insert(
            ctx,
            "Warehouse",
            json!({"name": name, "warehouse_name": name, "lft": v[0], "rgt": v[1], "is_group": v[2],
                "parent_warehouse": v[3], "company": v[4], "account": world["warehouses"][name.as_str()],
                "disabled": 0}),
        )?;
    }
    for (source, parenttype, parentfield) in [
        ("item", "Item", "item_defaults"),
        ("group", "Item Group", "item_group_defaults"),
        ("brand", "Brand", "brand_defaults"),
    ] {
        for (parent, defaults) in entries(&world["defaults"][source]) {
            let mut v = defaults.clone();
            v["name"] = Value::from(format!("{parent}-default"));
            v["parent"] = Value::from(parent.as_str());
            v["parenttype"] = Value::from(parenttype);
            v["parentfield"] = Value::from(parentfield);
            v["idx"] = Value::from(1);
            v["company"] = Value::from(COMPANY);
            for field in [
                "default_inventory_account",
                "inventory_account_currency",
                "expenses_added_to_stock_account",
                "expenses_added_to_stock_contra_account",
            ] {
                if v.get(field).is_none() {
                    v[field] = Value::Null;
                }
            }
            insert(ctx, "Item Default", v)?;
        }
    }
    single::set_value(
        ctx,
        "Accounts Settings",
        &[(
            "book_stock_expense_gl_entries",
            world["book_stock_expense"].clone(),
        )],
    )
}

fn load_ledger(ctx: &mut Ctx<'_>, voucher_type: &str, sles: &Value) -> Result<()> {
    ctx.store.delete("Stock Ledger Entry", &[])?;
    for sle in list(sles) {
        let mut v = sle.clone();
        v["voucher_type"] = Value::from(voucher_type);
        v["voucher_no"] = Value::from("V-1");
        v["company"] = Value::from(COMPANY);
        v["is_cancelled"] = Value::from(0);
        insert(ctx, "Stock Ledger Entry", v)?;
    }
    Ok(())
}

/// Perbedaan pertama antara baris Python dan Rust.
fn difference(expected: &Value, posting: &Posting) -> Option<String> {
    let e = &posting.entry;
    let date = e.posting_date.map(|d| d.to_string());
    let texts = [
        ("company", e.company.as_deref()),
        ("posting_date", date.as_deref()),
        ("fiscal_year", e.fiscal_year.as_deref()),
        ("voucher_type", e.voucher_type.as_deref()),
        ("voucher_no", e.voucher_no.as_deref()),
        ("voucher_subtype", e.voucher_subtype.as_deref()),
        ("account", e.account.as_deref()),
        ("against", e.against.as_deref()),
        ("cost_center", e.cost_center.as_deref()),
        ("project", e.project.as_deref()),
        ("remarks", e.remarks.as_deref()),
        ("is_opening", e.is_opening.as_deref()),
        ("account_currency", e.account_currency.as_deref()),
        ("transaction_currency", e.transaction_currency.as_deref()),
    ];
    for (field, got) in texts {
        let want = expected[field].as_str().unwrap_or("");
        if want != got.unwrap_or("") {
            return Some(format!("{field}: harap {want:?}, dapat {got:?}"));
        }
    }
    let amounts = [
        ("debit", e.debit),
        ("credit", e.credit),
        ("debit_in_account_currency", e.debit_in_account_currency),
        ("credit_in_account_currency", e.credit_in_account_currency),
        ("transaction_exchange_rate", e.transaction_exchange_rate),
        ("debit_in_transaction_currency", e.debit_in_transaction_currency),
        ("credit_in_transaction_currency", e.credit_in_transaction_currency),
    ];
    for (field, got) in amounts {
        let want = expected[field].as_f64().unwrap_or(0.0);
        let got: f64 = got.to_string().parse().unwrap_or(f64::NAN);
        let same = (want - got).abs() <= 1e-9 * want.abs().max(1.0);
        if !same {
            return Some(format!("{field}: harap {want}, dapat {got}"));
        }
    }
    None
}

#[test]
fn stock_gl_matches_python() -> Result<()> {
    let golden: Value = serde_json::from_str(include_str!("golden/stock_gl.json"))?;
    setup!(ctx);
    fixed_masters(&mut ctx)?;
    for (code, v) in entries(&golden["items"]) {
        item(&mut ctx, code, &v[0], &v[1], &v[2])?;
    }
    let worlds = list(&golden["worlds"]);
    assert!(worlds.len() >= 150);
    let mut failures = Vec::new();
    for (w, world) in worlds.iter().enumerate() {
        load_world(&mut ctx, &golden, world)?;
        for (c, case) in list(&world["cases"]).iter().enumerate() {
            let doc = &case["doc"];
            let doctype = doc["doctype"].as_str().unwrap_or("");
            load_ledger(&mut ctx, doctype, &case["sles"])?;
            let o = &case["options"];
            let options = GlOptions {
                default_expense_account: o["default_expense_account"].as_str().map(str::to_string),
                default_cost_center: o["default_cost_center"].as_str().map(str::to_string),
                enforce_pl_expense_account: o["enforce_pl_expense_account"] == true,
                book_expenses_added_to_stock: o["book_expenses_added_to_stock"] == true,
            };
            let result = compose(&mut ctx, doctype, doc, InventoryAccounts::new(), &options);
            let expected = &case["result"];
            let problem = match (&result, expected["error"].as_str()) {
                (Ok(got), None) => {
                    let want = list(&expected["gl"]);
                    if want.len() == got.len() {
                        want.iter().zip(got).find_map(|(w, g)| difference(w, g))
                    } else {
                        Some(format!("jumlah baris: harap {}, dapat {}", want.len(), got.len()))
                    }
                }
                (Err(e), Some(error)) if e.to_string() == error => None,
                (Err(e), _) => Some(format!("harap {expected}, dapat error {e}")),
                (Ok(got), Some(error)) => Some(format!("harap error {error}, dapat {} baris", got.len())),
            };
            if let Some(problem) = problem {
                failures.push(format!("dunia {w} kasus {c}: {problem}"));
            }
        }
        if failures.len() >= 8 {
            break;
        }
    }
    assert!(failures.is_empty(), "gagal:\n{}", failures.join("\n"));
    Ok(())
}

fn ledger_rows(ctx: &mut Ctx<'_>, cancelled: i64) -> Result<Vec<Row>> {
    ctx.store
        .find("GL Entry", &[("is_cancelled", Value::from(cancelled))])
}

#[test]
fn submit_posts_and_cancel_reverses() -> Result<()> {
    setup!(ctx);
    fixed_masters(&mut ctx)?;
    item(&mut ctx, "I1", &json!("G1"), &Value::Null, &json!(1))?;
    insert(
        &mut ctx,
        "Currency",
        json!({"name": "IDR", "currency_name": "IDR", "enabled": 1}),
    )?;
    insert(
        &mut ctx,
        "Company",
        json!({"name": COMPANY, "company_name": COMPANY, "abbr": "C", "default_currency": "IDR",
            "enable_perpetual_inventory": 0, "enable_item_wise_inventory_account": 0}),
    )?;
    insert(
        &mut ctx,
        "Cost Center",
        json!({"name": "Main", "cost_center_name": "Main", "company": COMPANY, "is_group": 0, "disabled": 0}),
    )?;
    account(&mut ctx, "Stock A", "IDR", "Balance Sheet", "Stock")?;
    account(&mut ctx, "COGS", "IDR", "Profit and Loss", "")?;
    insert(
        &mut ctx,
        "Warehouse",
        json!({"name": "W1", "warehouse_name": "W1", "company": COMPANY, "lft": 1, "rgt": 2, "is_group": 0,
            "account": "Stock A", "disabled": 0}),
    )?;
    insert(
        &mut ctx,
        "Stock Entry",
        json!({"name": "V-1", "company": COMPANY, "docstatus": 1}),
    )?;
    let mut doc = json!({"name": "V-1", "company": COMPANY, "posting_date": "2026-05-10", "docstatus": 1,
        "currency": "IDR", "conversion_rate": 1, "stock_entry_type": "Material Issue",
        "items": [{"name": "r1", "idx": 1, "item_code": "I1", "expense_account": "COGS", "cost_center": "Main"}]});
    load_ledger(
        &mut ctx,
        "Stock Entry",
        &json!([{"name": "SLE-1", "voucher_detail_no": "r1", "item_code": "I1", "warehouse": "W1",
            "stock_value_difference": -2500.5}]),
    )?;

    // tanpa perpetual inventory tidak ada GL
    make_gl_entries(&mut ctx, "Stock Entry", &doc, &GlOptions::default())?;
    assert!(ledger_rows(&mut ctx, 0)?.is_empty());

    ctx.store.delete("Company", &[])?;
    insert(
        &mut ctx,
        "Company",
        json!({"name": COMPANY, "company_name": COMPANY, "abbr": "C", "default_currency": "IDR",
            "enable_perpetual_inventory": 1, "enable_item_wise_inventory_account": 0}),
    )?;
    make_gl_entries(&mut ctx, "Stock Entry", &doc, &GlOptions::default())?;
    let posted = ledger_rows(&mut ctx, 0)?;
    assert_eq!(posted.len(), 2);
    let amount = |row: &Row, field: &str| {
        row.get(field).map_or(0.0, |v| {
            frappe_core::num::flt(v).to_string().parse().unwrap_or(0.0)
        })
    };
    for entry in &posted {
        let account = entry.get("account").and_then(Value::as_str);
        // nilai keluar: persediaan dikredit, harga pokok didebit
        let (debit, credit) = if account == Some("COGS") {
            (2500.5, 0.0)
        } else {
            (0.0, 2500.5)
        };
        assert_eq!((amount(entry, "debit"), amount(entry, "credit")), (debit, credit));
        assert_eq!(
            entry.get("voucher_subtype").and_then(Value::as_str),
            Some("Material Issue")
        );
    }

    doc["docstatus"] = Value::from(2);
    make_gl_entries(&mut ctx, "Stock Entry", &doc, &GlOptions::default())?;
    assert!(ledger_rows(&mut ctx, 0)?.is_empty());
    assert_eq!(ledger_rows(&mut ctx, 1)?.len(), 4);
    Ok(())
}
