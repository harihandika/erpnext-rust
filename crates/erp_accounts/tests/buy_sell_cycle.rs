//! Siklus beli dan jual dengan stok: Purchase Receipt -> Purchase Invoice -> bayar, lalu Delivery Note ->
//! Sales Invoice -> terima pembayaran. Akun perantara harus kembali nol.

use std::sync::atomic::{AtomicU32, Ordering};

use erp_accounts::{PaymentEntry, PurchaseInvoice, SalesInvoice};
use erp_stock::{DeliveryNote, PurchaseReceipt};
use frappe_core::meta::chrono::{Duration, NaiveDate, NaiveDateTime};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Controller, Ctx, Registry, Result, Row, builtin, document, test_store};

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    erp_stock::register(&mut reg)?;
    erp_accounts::register(&mut reg)?;
    reg.load_json(erp_party::DOCTYPE_JSON)?;
    Ok(reg)
}

fn clock() -> NaiveDateTime {
    static TICK: AtomicU32 = AtomicU32::new(0);
    let base = NaiveDate::from_ymd_opt(2026, 12, 22)
        .and_then(|d| d.and_hms_opt(8, 0, 0))
        .expect("jam");
    base + Duration::milliseconds(i64::from(TICK.fetch_add(1, Ordering::Relaxed)))
}

fn row(v: Value) -> Result<Row> {
    Ok(serde_json::from_value(v)?)
}

fn fixtures(ctx: &mut Ctx<'_>) -> Result<()> {
    let company = json!({"name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR",
        "enable_perpetual_inventory": 1, "default_receivable_account": "Piutang - C",
        "default_income_account": "Penjualan - C", "default_payable_account": "Hutang - C",
        "default_expense_account": "HPP - C", "stock_received_but_not_billed": "Belum Ditagih - C",
        "stock_adjustment_account": "Selisih - C", "cost_center": "Utama - C", "docstatus": 0});
    ctx.store.insert("Company", row(company)?)?;
    ctx.store.insert(
        "Fiscal Year",
        row(
            json!({"name": "2026", "year_start_date": "2026-01-01", "year_end_date": "2026-12-31",
            "disabled": 0, "docstatus": 0}),
        )?,
    )?;
    for (name, kind, report) in [
        ("Kas", "Cash", "Balance Sheet"),
        ("Piutang", "Receivable", "Balance Sheet"),
        ("Hutang", "Payable", "Balance Sheet"),
        ("Persediaan", "Stock", "Balance Sheet"),
        ("Belum Ditagih", "Stock Received But Not Billed", "Balance Sheet"),
        ("Selisih", "Stock Adjustment", "Profit and Loss"),
        ("HPP", "Cost of Goods Sold", "Profit and Loss"),
        ("Penjualan", "Income Account", "Profit and Loss"),
    ] {
        ctx.store.insert(
            "Account",
            row(
                json!({"name": format!("{name} - C"), "account_name": name, "company": "_C", "is_group": 0,
                "report_type": report, "account_type": kind, "account_currency": "IDR", "docstatus": 0,
                "lft": 0, "rgt": 0}),
            )?,
        )?;
    }
    ctx.store.insert(
        "Cost Center",
        row(json!({"name": "Utama - C", "company": "_C", "is_group": 0, "docstatus": 0}))?,
    )?;
    ctx.store.insert(
        "Warehouse",
        row(
            json!({"name": "Gudang - C", "company": "_C", "is_group": 0, "account": "Persediaan - C",
            "docstatus": 0}),
        )?,
    )?;
    ctx.store.insert(
        "Item",
        row(
            json!({"name": "A", "item_code": "A", "item_name": "Barang A", "is_stock_item": 1,
            "stock_uom": "Nos", "valuation_method": "Moving Average", "docstatus": 0}),
        )?,
    )?;
    Ok(())
}

fn submit<T: Controller>(ctx: &mut Ctx<'_>, value: Value) -> Result<T> {
    let mut doc: T = serde_json::from_value(value)?;
    document::insert(ctx, &mut doc)?;
    document::submit(ctx, &mut doc)?;
    Ok(doc)
}

fn number(row: &Row, key: &str) -> Decimal {
    row.get(key)
        .map_or(Decimal::ZERO, frappe_core::num::flt)
        .normalize()
}

fn balance(ctx: &mut Ctx<'_>, account: &str) -> Result<Decimal> {
    Ok(ctx
        .store
        .find("GL Entry", &[("account", Value::from(account))])?
        .iter()
        .map(|r| number(r, "debit") - number(r, "credit"))
        .sum::<Decimal>()
        .normalize())
}

fn balances(ctx: &mut Ctx<'_>) -> Result<Vec<(&'static str, i64)>> {
    let mut out = Vec::new();
    for name in [
        "Kas",
        "Piutang",
        "Hutang",
        "Persediaan",
        "Belum Ditagih",
        "Selisih",
        "HPP",
        "Penjualan",
    ] {
        let value = balance(ctx, &format!("{name} - C"))?;
        if !value.is_zero() {
            out.push((name, value.to_string().parse().expect("bulat")));
        }
    }
    Ok(out)
}

fn bin(ctx: &mut Ctx<'_>) -> Result<(Decimal, Decimal)> {
    let rows = ctx
        .store
        .find("Bin", &[("warehouse", Value::from("Gudang - C"))])?;
    Ok((number(&rows[0], "actual_qty"), number(&rows[0], "stock_value")))
}

fn payment(kind: &str, invoice: &str, name: &str, amount: i64) -> Value {
    let (party_type, party, from, to) = if kind == "Pay" {
        ("Supplier", "PT Sumber", "Kas - C", "Hutang - C")
    } else {
        ("Customer", "Budi", "Piutang - C", "Kas - C")
    };
    json!({"payment_type": kind, "company": "_C", "party_type": party_type, "party": party,
        "naming_series": "ACC-PAY-.YYYY.-", "paid_from": from, "paid_to": to, "paid_amount": amount,
        "references": [{"reference_doctype": invoice, "reference_name": name, "allocated_amount": amount}]})
}

#[test]
fn buy_then_sell() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = clock;
    fixtures(&mut ctx)?;
    ctx.flags.ignore_links = true; // pihak, UOM, mata uang tidak dibuat

    let pr: PurchaseReceipt = submit(
        &mut ctx,
        json!({"company": "_C", "supplier": "PT Sumber", "naming_series": "MAT-PRE-.YYYY.-",
            "set_warehouse": "Gudang - C", "items": [{"item_code": "A", "qty": 10, "rate": 1000}]}),
    )?;
    assert_eq!(
        (pr.net_total, pr.status.as_deref()),
        (Decimal::from(10_000), Some("To Bill"))
    );
    assert_eq!(bin(&mut ctx)?, (Decimal::from(10), Decimal::from(10_000)));
    assert_eq!(
        balances(&mut ctx)?,
        [("Persediaan", 10_000), ("Belum Ditagih", -10_000)]
    );

    let pi: PurchaseInvoice = submit(
        &mut ctx,
        json!({"company": "_C", "supplier": "PT Sumber", "naming_series": "ACC-PINV-.YYYY.-",
            "buying_price_list": "Standard Buying", "items": [{"item_code": "A", "qty": 10, "rate": 1000}]}),
    )?;
    assert_eq!(pi.items[0].expense_account.as_deref(), Some("Belum Ditagih - C"));
    assert_eq!(balances(&mut ctx)?, [("Hutang", -10_000), ("Persediaan", 10_000)]);
    submit::<PaymentEntry>(
        &mut ctx,
        payment("Pay", "Purchase Invoice", &pi.base.name, 10_000),
    )?;
    assert_eq!(balances(&mut ctx)?, [("Kas", -10_000), ("Persediaan", 10_000)]);

    let dn_value = json!({"company": "_C", "customer": "Budi", "naming_series": "MAT-DN-.YYYY.-",
        "set_warehouse": "Gudang - C", "selling_price_list": "Standard Selling",
        "items": [{"item_code": "A", "qty": 4, "rate": 1500}]});
    let mut dn: DeliveryNote = submit(&mut ctx, dn_value.clone())?;
    assert_eq!(bin(&mut ctx)?, (Decimal::from(6), Decimal::from(6000)));
    let saved: DeliveryNote = document::get(&mut ctx, &dn.base.name)?;
    assert_eq!(saved.items[0].incoming_rate, Decimal::from(1000));
    assert_eq!(
        balances(&mut ctx)?,
        [("Kas", -10_000), ("Persediaan", 6000), ("HPP", 4000)]
    );
    let si: SalesInvoice = submit(
        &mut ctx,
        json!({"company": "_C", "customer": "Budi", "naming_series": "ACC-SINV-.YYYY.-",
            "selling_price_list": "Standard Selling", "items": [{"item_code": "A", "qty": 4, "rate": 1500}]}),
    )?;
    submit::<PaymentEntry>(&mut ctx, payment("Receive", "Sales Invoice", &si.base.name, 6000))?;
    // laba kotor 2000: penjualan 6000 - HPP 4000
    assert_eq!(
        balances(&mut ctx)?,
        [
            ("Kas", -4000),
            ("Persediaan", 6000),
            ("HPP", 4000),
            ("Penjualan", -6000)
        ]
    );

    // batalkan pengiriman: stok dan HPP kembali
    let mut current: DeliveryNote = document::get(&mut ctx, &dn.base.name)?;
    document::cancel(&mut ctx, &mut current)?;
    assert_eq!(bin(&mut ctx)?, (Decimal::from(10), Decimal::from(10_000)));
    assert_eq!(
        balances(&mut ctx)?,
        [("Kas", -4000), ("Persediaan", 10_000), ("Penjualan", -6000)]
    );

    // stok tidak cukup
    dn = serde_json::from_value(dn_value)?;
    dn.items[0].qty = Decimal::from(11);
    document::insert(&mut ctx, &mut dn)?;
    let error = document::submit(&mut ctx, &mut dn).expect_err("stok kurang");
    assert!(
        error.to_string().starts_with("1 units of Item A needed"),
        "{error}"
    );
    Ok(())
}
