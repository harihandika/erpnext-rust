//! Siklus beli dan jual dengan stok: Purchase Receipt -> Purchase Invoice -> bayar, lalu Delivery Note ->
//! Sales Invoice -> terima pembayaran. Akun perantara harus kembali nol.

use std::sync::atomic::{AtomicU32, Ordering};

use erp_accounts::{PaymentEntry, PurchaseInvoice, SalesInvoice};
use erp_buying::PurchaseOrder;
use erp_selling::SalesOrder;
use erp_stock::{DeliveryNote, MaterialRequest, PurchaseReceipt};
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
    erp_selling::register(&mut reg)?;
    erp_buying::register(&mut reg)?;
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
            json!({"name": "A", "item_code": "A", "item_name": "Barang A", "item_group": "Produk",
            "is_stock_item": 1,
            "stock_uom": "Nos", "valuation_method": "Moving Average", "docstatus": 0}),
        )?,
    )?;
    for (name, side) in [("Standard Selling", "selling"), ("Standard Buying", "buying")] {
        ctx.store.insert(
            "Price List",
            row(
                json!({"name": name, "price_list_name": name, "enabled": 1, side: 1, "currency": "IDR",
                "docstatus": 0}),
            )?,
        )?;
    }
    ctx.store.insert(
        "Customer",
        row(json!({"name": "Budi", "customer_name": "Budi", "docstatus": 0}))?,
    )?;
    ctx.store.insert(
        "Supplier",
        row(json!({"name": "PT Sumber", "supplier_name": "PT Sumber", "docstatus": 0}))?,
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
    // akun beban kiriman klien untuk item stok diganti
    let mut wrong: PurchaseInvoice =
        serde_json::from_value(json!({"company": "_C", "supplier": "PT Sumber",
        "naming_series": "ACC-PINV-.YYYY.-", "buying_price_list": "Standard Buying",
        "items": [{"item_code": "A", "qty": 1, "rate": 1, "expense_account": "HPP - C"}]}))?;
    document::insert(&mut ctx, &mut wrong)?;
    assert_eq!(
        wrong.items[0].expense_account.as_deref(),
        Some("Belum Ditagih - C")
    );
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

/// Status dan persen order: `(status, per_delivered|per_received, per_billed)`.
fn progress(ctx: &mut Ctx<'_>, doctype: &str, name: &str, field: &str) -> Result<(String, Decimal, Decimal)> {
    let rows = ctx.store.find(doctype, &[("name", Value::from(name))])?;
    let status = rows[0]
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Ok((status, number(&rows[0], field), number(&rows[0], "per_billed")))
}

fn state(status: &str, done: i64, billed: i64) -> (String, Decimal, Decimal) {
    (status.to_string(), Decimal::from(done), Decimal::from(billed))
}

#[test]
fn orders_track_delivery_receipt_and_billing() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = clock;
    fixtures(&mut ctx)?;
    ctx.flags.ignore_links = true;

    // beli: PO 10 -> PR 4 + 6 -> PI
    let po: PurchaseOrder = submit(
        &mut ctx,
        json!({"company": "_C", "supplier": "PT Sumber", "naming_series": "PUR-ORD-.YYYY.-",
            "schedule_date": "2026-12-31", "buying_price_list": "Standard Buying", "items": [{"item_code": "A", "qty": 10, "rate": 1000,
            "warehouse": "Gudang - C"}]}),
    )?;
    // uang muka ke supplier dicatat pada order, dan hilang lagi saat dibatalkan
    let advance_paid = |ctx: &mut Ctx<'_>| -> Result<Decimal> {
        Ok(ctx
            .store
            .find("Purchase Order", &[("name", Value::from(po.base.name.as_str()))])?
            .first()
            .map(|r| number(r, "advance_paid"))
            .unwrap_or_default())
    };
    let mut advance: PaymentEntry = submit(&mut ctx, payment("Pay", "Purchase Order", &po.base.name, 1000))?;
    assert_eq!(advance_paid(&mut ctx)?, Decimal::from(1000));
    let ledger = |ctx: &mut Ctx<'_>| -> Result<(usize, Decimal)> {
        let filters = [("against_voucher_no", Value::from(po.base.name.as_str()))];
        let rows = ctx.store.find("Advance Payment Ledger Entry", &filters)?;
        let live = rows.iter().filter(|r| number(r, "delinked").is_zero());
        Ok((rows.len(), live.map(|r| number(r, "amount")).sum()))
    };
    // utang: debit Payment Entry mengurangi saldo, jadi nilainya negatif
    assert_eq!(ledger(&mut ctx)?, (1, Decimal::from(-1000)));
    document::cancel(&mut ctx, &mut advance)?;
    assert_eq!(advance_paid(&mut ctx)?, Decimal::ZERO);
    assert_eq!(ledger(&mut ctx)?.1, Decimal::ZERO);
    let order_row = po.items[0].base.name.clone();
    let progress_po = |ctx: &mut Ctx<'_>| progress(ctx, "Purchase Order", &po.base.name, "per_received");
    assert_eq!(progress_po(&mut ctx)?, state("To Receive and Bill", 0, 0));
    let receipt = |qty: i64| {
        json!({"company": "_C", "supplier": "PT Sumber", "naming_series": "MAT-PRE-.YYYY.-",
            "set_warehouse": "Gudang - C", "items": [{"item_code": "A", "qty": qty, "rate": 1000,
            "purchase_order": po.base.name, "purchase_order_item": order_row}]})
    };
    let first: PurchaseReceipt = submit(&mut ctx, receipt(4))?;
    assert_eq!(progress_po(&mut ctx)?, state("To Receive and Bill", 40, 0));
    let over = submit::<PurchaseReceipt>(&mut ctx, receipt(7)).expect_err("melebihi order");
    assert!(
        over.to_string()
            .starts_with("This document is over limit by qty 1"),
        "{over}"
    );
    assert_eq!(progress_po(&mut ctx)?, state("To Receive and Bill", 40, 0));
    let second: PurchaseReceipt = submit(&mut ctx, receipt(6))?;
    assert_eq!(progress_po(&mut ctx)?, state("To Bill", 100, 0));

    // invoice yang hanya menunjuk PO ditolak karena barangnya sudah diterima
    let lines: Vec<Value> = [(&first, 4), (&second, 6)]
        .iter()
        .map(|(pr, qty)| {
            json!({"item_code": "A", "qty": qty, "rate": 1000, "purchase_order": po.base.name,
                "po_detail": order_row, "purchase_receipt": pr.base.name, "pr_detail": pr.items[0].base.name})
        })
        .collect();
    let bill = |items: &[Value]| {
        json!({"company": "_C", "supplier": "PT Sumber", "naming_series": "ACC-PINV-.YYYY.-",
            "buying_price_list": "Standard Buying", "items": items})
    };
    let loose = json!({"item_code": "A", "qty": 10, "rate": 1000, "purchase_order": po.base.name,
        "po_detail": order_row});
    let error = submit::<PurchaseInvoice>(&mut ctx, bill(&[loose])).expect_err("tanpa pr_detail");
    assert!(error.to_string().contains("already fulfilled"), "{error}");
    let mut pi: PurchaseInvoice = submit(&mut ctx, bill(&lines))?;
    assert_eq!(progress_po(&mut ctx)?, state("Completed", 100, 100));
    let receipt_state = progress(&mut ctx, "Purchase Receipt", &first.base.name, "per_billed")?;
    assert_eq!(receipt_state, state("Completed", 100, 100));
    assert_eq!(balances(&mut ctx)?, [("Hutang", -10_000), ("Persediaan", 10_000)]);
    document::cancel(&mut ctx, &mut pi)?;
    assert_eq!(progress_po(&mut ctx)?, state("To Bill", 100, 0));

    // jual: SO 5 -> DN 5 -> SI
    let so: SalesOrder = submit(
        &mut ctx,
        json!({"company": "_C", "customer": "Budi", "naming_series": "SAL-ORD-.YYYY.-",
            "delivery_date": "2026-12-31", "selling_price_list": "Standard Selling", "items": [{"item_code": "A", "qty": 5, "rate": 1500,
            "warehouse": "Gudang - C"}]}),
    )?;
    let order_row = so.items[0].base.name.clone();
    let progress_so = |ctx: &mut Ctx<'_>| progress(ctx, "Sales Order", &so.base.name, "per_delivered");
    assert_eq!(progress_so(&mut ctx)?, state("To Deliver and Bill", 0, 0));
    let mut dn: DeliveryNote = submit(
        &mut ctx,
        json!({"company": "_C", "customer": "Budi", "naming_series": "MAT-DN-.YYYY.-",
            "set_warehouse": "Gudang - C", "selling_price_list": "Standard Selling",
            "items": [{"item_code": "A", "qty": 5, "rate": 1500,
            "against_sales_order": so.base.name, "so_detail": order_row}]}),
    )?;
    assert_eq!(progress_so(&mut ctx)?, state("To Bill", 100, 0));
    let si: SalesInvoice = submit(
        &mut ctx,
        json!({"company": "_C", "customer": "Budi", "naming_series": "ACC-SINV-.YYYY.-",
            "selling_price_list": "Standard Selling", "items": [{"item_code": "A", "qty": 5, "rate": 1500,
            "sales_order": so.base.name, "so_detail": order_row, "delivery_note": dn.base.name,
            "dn_detail": dn.items[0].base.name}]}),
    )?;
    assert_eq!(progress_so(&mut ctx)?, state("Completed", 100, 100));
    let delivery_state = progress(&mut ctx, "Delivery Note", &dn.base.name, "per_billed")?;
    assert_eq!(delivery_state, state("Completed", 100, 100));
    assert_eq!(si.grand_total, Decimal::from(7500));

    // invoice buatan Python dengan update_stock ikut memenuhi order: Rust menolak daripada menimpanya
    ctx.store.insert(
        "Sales Invoice",
        row(json!({"name": "PY-SI", "docstatus": 1, "update_stock": 1}))?,
    )?;
    ctx.store.insert(
        "Sales Invoice Item",
        row(
            json!({"name": "PY-ROW", "parent": "PY-SI", "parenttype": "Sales Invoice", "docstatus": 1,
            "so_detail": order_row, "qty": 1}),
        )?,
    )?;
    let blocked = submit::<DeliveryNote>(
        &mut ctx,
        json!({"company": "_C", "customer": "Budi", "naming_series": "MAT-DN-.YYYY.-",
            "set_warehouse": "Gudang - C", "selling_price_list": "Standard Selling",
            "items": [{"item_code": "A", "qty": 1, "rate": 1500, "against_sales_order": so.base.name,
            "so_detail": order_row}]}),
    )
    .expect_err("sumber lain");
    assert!(
        blocked.to_string().contains("also counts against this line"),
        "{blocked}"
    );

    // pengiriman yang sudah ditagih tidak bisa dibatalkan
    ctx.flags.ignore_links = false;
    let mut current: DeliveryNote = document::get(&mut ctx, &dn.base.name)?;
    let error = document::cancel(&mut ctx, &mut current).expect_err("sudah ditagih");
    assert!(
        error.to_string().contains("is linked with Sales Invoice"),
        "{error}"
    );
    dn = document::get(&mut ctx, &dn.base.name)?;
    assert_eq!(dn.status.as_deref(), Some("Completed"));
    Ok(())
}

/// Anggaran submit 3000 untuk akun HPP di cost center utama; `extra` memilih kategori dan aksinya.
fn stop_budget(ctx: &mut Ctx<'_>, extra: Value) -> Result<()> {
    let mut budget = row(
        json!({"name": "BUD-1", "naming_series": "BUDGET-.########", "docstatus": 1, "company": "_C",
        "budget_against": "Cost Center", "cost_center": "Utama - C", "account": "HPP - C",
        "budget_amount": 3000, "from_fiscal_year": "2026", "to_fiscal_year": "2026",
        "budget_start_date": "2026-01-01", "budget_end_date": "2026-12-31", "commitment_version": 0}),
    )?;
    budget.extend(row(extra)?);
    ctx.store.insert("Budget", budget)?;
    Ok(())
}

/// Submit Material Request pembelian yang melampaui anggaran ditolak (`Stop`); yang masih muat lolos.
#[test]
fn material_request_over_budget_is_stopped() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = clock;
    fixtures(&mut ctx)?;
    ctx.flags.ignore_links = true;
    stop_budget(
        &mut ctx,
        json!({"applicable_on_material_request": 1, "action_if_annual_budget_exceeded_on_mr": "Stop",
            "action_if_accumulated_monthly_budget_exceeded_on_mr": "Ignore"}),
    )?;
    let request = |qty: i64| {
        json!({"material_request_type": "Purchase", "company": "_C", "naming_series": "MAT-MR-.YYYY.-",
            "transaction_date": "2026-12-22", "schedule_date": "2026-12-31",
            "items": [{"item_code": "A", "qty": qty, "rate": 1000, "warehouse": "Gudang - C",
            "expense_account": "HPP - C", "cost_center": "Utama - C"}]})
    };
    let indented = |ctx: &mut Ctx<'_>| -> Result<Decimal> {
        let rows = ctx
            .store
            .find("Bin", &[("warehouse", Value::from("Gudang - C"))])?;
        Ok(number(&rows[0], "indented_qty"))
    };
    submit::<MaterialRequest>(&mut ctx, request(2))?;
    assert_eq!(indented(&mut ctx)?, Decimal::from(2));
    let mut over: MaterialRequest = serde_json::from_value(request(2))?;
    document::insert(&mut ctx, &mut over)?;
    let name = over.base.name.clone();
    let error = document::submit(&mut ctx, &mut over).expect_err("melebihi anggaran");
    assert_eq!(error.kind(), "BudgetError", "{error}");
    // penolakan membatalkan seluruh transaksi
    let saved: MaterialRequest = document::get(&mut ctx, &name)?;
    assert_eq!(saved.status.as_deref(), Some("Draft"));
    assert_eq!(indented(&mut ctx)?, Decimal::from(2));
    // pengendali anggaran lama belum diport untuk Material Request: ditolak selama company punya anggaran
    let legacy = [("use_legacy_budget_controller", Value::from(1))];
    frappe_core::single::set_value(&mut ctx, "Accounts Settings", &legacy)?;
    let error = submit::<MaterialRequest>(&mut ctx, request(1)).expect_err("anggaran lama");
    assert!(error.to_string().contains("Legacy Budget Controller"), "{error}");
    Ok(())
}

/// GL dokumen stok (Delivery Note) juga diperiksa: HPP yang melampaui anggaran ditolak sebelum diposting.
#[test]
fn stock_gl_over_budget_is_stopped() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = clock;
    fixtures(&mut ctx)?;
    ctx.flags.ignore_links = true;
    stop_budget(
        &mut ctx,
        json!({"applicable_on_booking_actual_expenses": 1, "action_if_annual_budget_exceeded": "Stop",
            "action_if_accumulated_monthly_budget_exceeded": "Ignore"}),
    )?;
    submit::<PurchaseReceipt>(
        &mut ctx,
        json!({"company": "_C", "supplier": "PT Sumber", "naming_series": "MAT-PRE-.YYYY.-",
            "set_warehouse": "Gudang - C", "items": [{"item_code": "A", "qty": 10, "rate": 1000}]}),
    )?;
    let delivery = || {
        json!({"company": "_C", "customer": "Budi", "naming_series": "MAT-DN-.YYYY.-",
            "set_warehouse": "Gudang - C", "selling_price_list": "Standard Selling",
            "items": [{"item_code": "A", "qty": 2, "rate": 1500}]})
    };
    submit::<DeliveryNote>(&mut ctx, delivery())?;
    assert_eq!(balance(&mut ctx, "HPP - C")?, Decimal::from(2000));
    let over = submit::<DeliveryNote>(&mut ctx, delivery()).expect_err("melebihi anggaran");
    assert_eq!(over.kind(), "BudgetError", "{over}");
    assert_eq!(balance(&mut ctx, "HPP - C")?, Decimal::from(2000));
    assert_eq!(bin(&mut ctx)?, (Decimal::from(8), Decimal::from(8000)));
    Ok(())
}

/// Sales Order dan Purchase Order memakai mesin transaksi bersama: harga dari Item Price dan nilai bawaan pihak
/// (`set_missing_values`), jadwal pembayaran dari termin Customer, supplier ditahan (`AccountsController.validate`),
/// dan anggaran Purchase Order saat submit (`BudgetValidation`).
#[test]
fn orders_use_shared_transaction_controller() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = clock;
    fixtures(&mut ctx)?;
    ctx.flags.ignore_links = true;
    for (doctype, value) in [
        (
            "Item Price",
            json!({"name": "IP-S", "item_code": "A", "price_list": "Standard Selling",
                "price_list_rate": 2000, "selling": 1, "currency": "IDR"}),
        ),
        (
            "Item Price",
            json!({"name": "IP-B", "item_code": "A", "price_list": "Standard Buying",
                "price_list_rate": 1200, "buying": 1, "currency": "IDR"}),
        ),
        (
            "Payment Terms Template",
            json!({"name": "50-50", "template_name": "50-50"}),
        ),
        (
            "Payment Terms Template Detail",
            json!({"name": "T1", "parent": "50-50", "parenttype": "Payment Terms Template",
                "parentfield": "terms", "idx": 1, "invoice_portion": 50,
                "due_date_based_on": "Day(s) after invoice date", "credit_days": 0}),
        ),
        (
            "Payment Terms Template Detail",
            json!({"name": "T2", "parent": "50-50", "parenttype": "Payment Terms Template",
                "parentfield": "terms", "idx": 2, "invoice_portion": 50,
                "due_date_based_on": "Day(s) after invoice date", "credit_days": 30}),
        ),
        (
            "Customer",
            json!({"name": "Tempo", "customer_name": "PT Tempo", "payment_terms": "50-50"}),
        ),
    ] {
        let mut value = row(value)?;
        value.insert("docstatus".into(), Value::from(0));
        ctx.store.insert(doctype, value)?;
    }

    let so: SalesOrder = submit(
        &mut ctx,
        json!({"company": "_C", "customer": "Tempo", "naming_series": "SAL-ORD-.YYYY.-",
            "delivery_date": "2026-12-31", "selling_price_list": "Standard Selling",
            "items": [{"item_code": "A", "qty": 3, "warehouse": "Gudang - C"}]}),
    )?;
    assert_eq!(so.customer_name.as_deref(), Some("PT Tempo"));
    assert_eq!(
        (
            so.items[0].price_list_rate.normalize(),
            so.items[0].rate.normalize()
        ),
        (Decimal::from(2000), Decimal::from(2000))
    );
    assert_eq!(so.grand_total.normalize(), Decimal::from(6000));
    assert_eq!(so.payment_terms_template.as_deref(), Some("50-50"));
    let schedule: Vec<(String, Decimal)> = so
        .payment_schedule
        .iter()
        .map(|r| {
            let due = r.get("due_date").and_then(Value::as_str).unwrap_or("");
            let amount = r
                .get("payment_amount")
                .map_or(Decimal::ZERO, frappe_core::num::flt);
            (due.to_string(), amount.normalize())
        })
        .collect();
    assert_eq!(
        schedule,
        [
            ("2026-12-22".to_string(), Decimal::from(3000)),
            ("2027-01-21".to_string(), Decimal::from(3000))
        ]
    );

    // anggaran Stop untuk Purchase Order: order pertama masih muat, order kedua melampauinya
    ctx.store.insert(
        "Budget",
        row(
            json!({"name": "BUD-1", "naming_series": "BUDGET-.########", "docstatus": 1, "company": "_C",
            "budget_against": "Cost Center", "cost_center": "Utama - C", "account": "HPP - C",
            "budget_amount": 3000, "from_fiscal_year": "2026", "to_fiscal_year": "2026",
            "budget_start_date": "2026-01-01", "budget_end_date": "2026-12-31",
            "applicable_on_purchase_order": 1, "action_if_annual_budget_exceeded_on_po": "Stop",
            "action_if_accumulated_monthly_budget_exceeded_on_po": "Ignore", "commitment_version": 0}),
        )?,
    )?;
    let order = |qty: i64| {
        json!({"company": "_C", "supplier": "PT Sumber", "naming_series": "PUR-ORD-.YYYY.-",
            "schedule_date": "2026-12-31", "buying_price_list": "Standard Buying",
            "items": [{"item_code": "A", "qty": qty, "warehouse": "Gudang - C",
            "expense_account": "HPP - C", "cost_center": "Utama - C"}]})
    };
    let po: PurchaseOrder = submit(&mut ctx, order(2))?;
    assert_eq!(po.supplier_name.as_deref(), Some("PT Sumber"));
    assert_eq!(
        (
            po.items[0].price_list_rate.normalize(),
            po.items[0].rate.normalize()
        ),
        (Decimal::from(1200), Decimal::from(1200))
    );
    assert_eq!(po.grand_total.normalize(), Decimal::from(2400));
    assert_eq!(po.payment_schedule.len(), 1);
    let over = submit::<PurchaseOrder>(&mut ctx, order(1)).expect_err("melebihi anggaran");
    assert_eq!(over.kind(), "BudgetError", "{over}");

    // pengendali anggaran lama belum diport: ditolak selama company punya anggaran
    let legacy = |value: i64| [("use_legacy_budget_controller", Value::from(value))];
    frappe_core::single::set_value(&mut ctx, "Accounts Settings", &legacy(1))?;
    let error = submit::<PurchaseOrder>(&mut ctx, order(1)).expect_err("anggaran lama");
    assert!(error.to_string().contains("Legacy Budget Controller"), "{error}");
    frappe_core::single::set_value(&mut ctx, "Accounts Settings", &legacy(0))?;

    // supplier ditahan
    frappe_core::store::set_value(
        ctx.store,
        "Supplier",
        "PT Sumber",
        &[("on_hold", Value::from(1)), ("hold_type", Value::from("All"))],
    )?;
    let blocked = submit::<PurchaseOrder>(&mut ctx, order(1)).expect_err("supplier ditahan");
    assert!(
        blocked
            .to_string()
            .contains("PT Sumber is blocked so this transaction cannot proceed"),
        "{blocked}"
    );
    Ok(())
}

/// Beda dari uji banding dengan Python (bench.yml): harga price list di PR/DN, cost center header invoice,
/// sisa tagihan di referensi pembayaran, dan ledger invoice yang dibatalkan.
#[test]
fn parity_prices_outstanding_and_cancel() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = clock;
    fixtures(&mut ctx)?;
    ctx.flags.ignore_links = true;
    for (name, list, side, rate) in [
        ("IP-S", "Standard Selling", "selling", 2000),
        ("IP-B", "Standard Buying", "buying", 1200),
    ] {
        ctx.store.insert(
            "Item Price",
            row(
                json!({"name": name, "item_code": "A", "price_list": list, "price_list_rate": rate,
                side: 1, "currency": "IDR", "docstatus": 0}),
            )?,
        )?;
    }
    frappe_core::single::set_value(
        &mut ctx,
        "Accounts Settings",
        &[("unlink_payment_on_cancellation_of_invoice", Value::from(1))],
    )?;
    let pr: PurchaseReceipt = submit(
        &mut ctx,
        json!({"company": "_C", "supplier": "PT Sumber", "naming_series": "MAT-PRE-.YYYY.-",
            "set_warehouse": "Gudang - C", "buying_price_list": "Standard Buying",
            "items": [{"item_code": "A", "qty": 10, "rate": 1300}]}),
    )?;
    assert_eq!(pr.items[0].price_list_rate.normalize(), Decimal::from(1200));
    assert_eq!(pr.items[0].rate.normalize(), Decimal::from(1300));
    let dn: DeliveryNote = submit(
        &mut ctx,
        json!({"company": "_C", "customer": "Budi", "naming_series": "MAT-DN-.YYYY.-",
            "set_warehouse": "Gudang - C", "selling_price_list": "Standard Selling",
            "items": [{"item_code": "A", "qty": 1, "rate": 2000}]}),
    )?;
    assert_eq!(dn.items[0].price_list_rate.normalize(), Decimal::from(2000));

    let pi: PurchaseInvoice = submit(
        &mut ctx,
        json!({"company": "_C", "supplier": "PT Sumber", "naming_series": "ACC-PINV-.YYYY.-",
            "buying_price_list": "Standard Buying", "items": [{"item_code": "A", "qty": 2, "rate": 1200}]}),
    )?;
    assert!(pi.cost_center.is_none());
    assert_eq!(pi.items[0].cost_center.as_deref(), Some("Utama - C"));
    let paid: PaymentEntry = submit(&mut ctx, payment("Pay", "Purchase Invoice", &pi.base.name, 2400))?;
    let mut paid: PaymentEntry = document::get(&mut ctx, &paid.base.name)?;
    assert!(paid.references[0].outstanding_amount.is_zero());
    document::cancel(&mut ctx, &mut paid)?;
    let mut current: PurchaseInvoice = document::get(&mut ctx, &pi.base.name)?;
    document::cancel(&mut ctx, &mut current)?;
    let cancelled: PurchaseInvoice = document::get(&mut ctx, &pi.base.name)?;
    assert_eq!(cancelled.outstanding_amount.normalize(), Decimal::from(2400));
    let entries = ctx
        .store
        .find("GL Entry", &[("voucher_no", Value::from(pi.base.name.as_str()))])?;
    assert!(!entries.is_empty());
    assert!(entries.iter().all(|e| {
        e.get("against_voucher")
            .and_then(Value::as_str)
            .unwrap_or("")
            .is_empty()
    }));
    Ok(())
}
