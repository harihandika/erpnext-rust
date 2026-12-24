//! Mapper Purchase Order (BUY-06-002, BUY-06-004): Purchase Order -> Purchase Receipt -> Purchase Invoice, dan
//! Purchase Order -> Purchase Invoice sebelum barang diterima. Port bagian `test_purchase_order.py`
//! (`test_make_purchase_receipt`, `test_make_purchase_receipt_respects_over_receipt_allowance`,
//! `test_make_purchase_invoice`, `test_full_qty_billed_below_amount_is_mapped_with_zero_qty`).

use std::sync::atomic::{AtomicU32, Ordering};

use erp_accounts::PurchaseInvoice;
use erp_buying::PurchaseOrder;
use erp_buying::mappers::{get_mapped_purchase_invoice, make_purchase_receipt};
use erp_stock::PurchaseReceipt;
use frappe_core::meta::chrono::{Duration, NaiveDate, NaiveDateTime};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Controller, Ctx, Registry, Result, Row, builtin, document, test_store};

const PATH: &str = "erpnext.buying.doctype.purchase_order.mapper";

// PostgreSQL di CI kehabisan lock bila banyak skema tes dibuat sekaligus; tes di file ini berjalan satu per satu.
static DB: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn lock_db() -> std::sync::MutexGuard<'static, ()> {
    DB.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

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
    for code in ["A", "B"] {
        ctx.store.insert(
            "Item",
            row(
                json!({"name": code, "item_code": code, "item_name": format!("Barang {code}"),
                "item_group": "Produk", "is_stock_item": 1, "stock_uom": "Nos",
                "valuation_method": "Moving Average", "docstatus": 0}),
            )?,
        )?;
    }
    ctx.store.insert(
        "Price List",
        row(
            json!({"name": "Standard Buying", "price_list_name": "Standard Buying", "enabled": 1,
            "buying": 1, "currency": "IDR", "docstatus": 0}),
        )?,
    )?;
    ctx.store.insert(
        "Supplier",
        row(json!({"name": "PT Sumber", "supplier_name": "PT Sumber", "docstatus": 0}))?,
    )?;
    Ok(())
}

/// Purchase Order dengan baris `(item, qty, rate)`.
fn order(lines: &[(&str, i64, i64)]) -> Value {
    let items: Vec<Value> = lines
        .iter()
        .map(|(item, qty, rate)| {
            json!({"item_code": item, "qty": qty, "rate": rate, "warehouse": "Gudang - C",
                "cost_center": "Utama - C"})
        })
        .collect();
    json!({"company": "_C", "supplier": "PT Sumber", "naming_series": "PUR-ORD-.YYYY.-",
        "schedule_date": "2026-12-31", "buying_price_list": "Standard Buying", "items": items})
}

fn submit<T: Controller>(ctx: &mut Ctx<'_>, value: Value) -> Result<T> {
    let mut doc: T = serde_json::from_value(value)?;
    document::insert(ctx, &mut doc)?;
    document::submit(ctx, &mut doc)?;
    Ok(doc)
}

/// Draf hasil mapper disimpan lalu di-submit.
fn save<T: Controller>(ctx: &mut Ctx<'_>, draft: Row) -> Result<T> {
    let mut doc: T = document::from_row(draft)?;
    document::insert(ctx, &mut doc)?;
    document::submit(ctx, &mut doc)?;
    Ok(doc)
}

fn number(row: &Row, key: &str) -> Decimal {
    row.get(key)
        .map_or(Decimal::ZERO, frappe_core::num::flt)
        .normalize()
}

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Baris `items` draf.
fn lines(draft: &Row) -> Vec<Row> {
    draft
        .get("items")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().filter_map(Value::as_object).cloned().collect())
        .unwrap_or_default()
}

fn qtys(draft: &Row) -> Vec<Decimal> {
    lines(draft).iter().map(|r| number(r, "qty")).collect()
}

/// Field `field` baris `index` draf diganti.
fn with_value(mut draft: Row, index: usize, field: &str, value: i64) -> Row {
    let line = draft
        .get_mut("items")
        .and_then(Value::as_array_mut)
        .and_then(|rows| rows.get_mut(index));
    if let Some(line) = line {
        line[field] = json!(value);
    }
    draft
}

/// Status dan persen order: `(status, per_received, per_billed)`.
fn progress(ctx: &mut Ctx<'_>, name: &str) -> Result<(String, Decimal, Decimal)> {
    let rows = ctx.store.find("Purchase Order", &[("name", Value::from(name))])?;
    let status = rows[0]
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Ok((
        status,
        number(&rows[0], "per_received"),
        number(&rows[0], "per_billed"),
    ))
}

fn state(status: &str, received: i64, billed: i64) -> (String, Decimal, Decimal) {
    (status.to_string(), Decimal::from(received), Decimal::from(billed))
}

macro_rules! setup {
    ($reg:ident, $ctx:ident) => {
        let _db = lock_db();
        let $reg = registry()?;
        let mut store = test_store(&$reg)?;
        let mut $ctx = Ctx::new(&mut *store, &$reg, "Administrator");
        $ctx.clock = clock;
        fixtures(&mut $ctx)?;
        $ctx.flags.ignore_links = true; // pihak, UOM, mata uang tidak dibuat
    };
}

/// PO -> PR sebagian -> PR sisanya -> PI dari tiap PR (jalur Python bila barang sudah diterima).
#[test]
fn order_to_receipt_to_invoice() -> Result<()> {
    setup!(reg, ctx);
    let po: PurchaseOrder = submit(&mut ctx, order(&[("A", 10, 1000)]))?;
    let line = po.items[0].base.name.clone();

    // seluruh qty order, dengan rujukan ke baris order
    let draft = make_purchase_receipt(&mut ctx, &po.base.name, None, &[])?;
    assert_eq!(
        (text(&draft, "doctype"), text(&draft, "supplier")),
        ("Purchase Receipt", "PT Sumber")
    );
    let rows = lines(&draft);
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (
            text(&rows[0], "purchase_order"),
            text(&rows[0], "purchase_order_item")
        ),
        (po.base.name.as_str(), line.as_str())
    );
    assert_eq!(
        (number(&rows[0], "qty"), number(&rows[0], "amount")),
        (Decimal::from(10), Decimal::from(10_000))
    );
    assert_eq!(number(&draft, "grand_total"), Decimal::from(10_000));

    // terima sebagian: draf berikutnya hanya berisi sisanya
    let first: PurchaseReceipt = save(&mut ctx, with_value(draft, 0, "qty", 4))?;
    assert_eq!(
        (
            first.items[0].purchase_order.as_deref(),
            first.items[0].purchase_order_item.as_deref()
        ),
        (Some(po.base.name.as_str()), Some(line.as_str()))
    );
    assert_eq!(
        progress(&mut ctx, &po.base.name)?,
        state("To Receive and Bill", 40, 0)
    );
    let rest = make_purchase_receipt(&mut ctx, &po.base.name, None, &[])?;
    assert_eq!(qtys(&rest), [Decimal::from(6)]);
    let second: PurchaseReceipt = save(&mut ctx, rest)?;
    assert_eq!(progress(&mut ctx, &po.base.name)?, state("To Bill", 100, 0));
    // semua sudah diterima: draf tanpa baris, seperti Python
    let done = make_purchase_receipt(&mut ctx, &po.base.name, None, &[])?;
    assert!(lines(&done).is_empty());

    // toleransi penerimaan lebih 50%: 10 sudah diterima, masih bisa 5 lagi
    let allowance = |value: i64| [("over_delivery_receipt_allowance", Value::from(value))];
    frappe_core::store::set_value(ctx.store, "Item", "A", &allowance(50))?;
    let extra = make_purchase_receipt(&mut ctx, &po.base.name, None, &[])?;
    assert_eq!(qtys(&extra), [Decimal::from(5)]);
    frappe_core::store::set_value(ctx.store, "Item", "A", &allowance(0))?;

    // invoice yang hanya menunjuk order ditolak karena barangnya sudah diterima (Python membaginya FIFO)
    let loose = get_mapped_purchase_invoice(&mut ctx, &po.base.name, None, &[])?;
    assert_eq!(qtys(&loose), [Decimal::from(10)]);
    assert_eq!(text(&lines(&loose)[0], "po_detail"), line);
    let mut invoice: PurchaseInvoice = document::from_row(loose)?;
    let error = document::insert(&mut ctx, &mut invoice).expect_err("tanpa pr_detail");
    assert!(error.to_string().contains("already fulfilled"), "{error}");

    // jalur Python: Purchase Receipt -> Purchase Invoice, baris menunjuk penerimaan dan order
    for receipt in [&first, &second] {
        let draft = erp_stock::mappers::make_purchase_invoice(&mut ctx, &receipt.base.name)?;
        let pi: PurchaseInvoice = save(&mut ctx, draft)?;
        assert_eq!(pi.items[0].po_detail.as_deref(), Some(line.as_str()));
    }
    assert_eq!(progress(&mut ctx, &po.base.name)?, state("Completed", 100, 100));
    let billed = get_mapped_purchase_invoice(&mut ctx, &po.base.name, None, &[])?;
    assert!(lines(&billed).is_empty());
    assert!(reg.method(&format!("{PATH}.make_purchase_receipt")).is_some());
    Ok(())
}

/// PO -> PI sebelum barang diterima, lalu barang tetap bisa diterima.
#[test]
fn order_to_invoice_before_receipt() -> Result<()> {
    setup!(reg, ctx);
    let po: PurchaseOrder = submit(&mut ctx, order(&[("A", 10, 1000)]))?;
    let line = po.items[0].base.name.clone();

    let draft = get_mapped_purchase_invoice(&mut ctx, &po.base.name, None, &[])?;
    assert_eq!(
        (text(&draft, "doctype"), text(&draft, "credit_to")),
        ("Purchase Invoice", "Hutang - C")
    );
    let rows = lines(&draft);
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (
            text(&rows[0], "purchase_order"),
            text(&rows[0], "po_detail"),
            text(&rows[0], "cost_center")
        ),
        (po.base.name.as_str(), line.as_str(), "Utama - C")
    );
    assert_eq!(
        (number(&rows[0], "qty"), number(&draft, "grand_total")),
        (Decimal::from(10), Decimal::from(10_000))
    );
    let schedule = draft
        .get("payment_schedule")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    assert_eq!(schedule, 1);

    let pi: PurchaseInvoice = save(&mut ctx, draft)?;
    assert_eq!(pi.grand_total.normalize(), Decimal::from(10_000));
    assert_eq!(pi.items[0].po_detail.as_deref(), Some(line.as_str()));
    assert_eq!(progress(&mut ctx, &po.base.name)?, state("To Receive", 0, 100));
    // sudah ditagih penuh: tidak ada baris lagi
    let billed = get_mapped_purchase_invoice(&mut ctx, &po.base.name, None, &[])?;
    assert!(lines(&billed).is_empty());
    // penerimaan tidak dipengaruhi tagihan
    let receipt = make_purchase_receipt(&mut ctx, &po.base.name, None, &[])?;
    assert_eq!(qtys(&receipt), [Decimal::from(10)]);
    assert!(reg.method(&format!("{PATH}.make_purchase_invoice")).is_some());
    Ok(())
}

/// "Get Items From": baris pilihan (`filtered_children`), draf yang sedang dibuka (`target_doc`), baris yang qty-nya
/// sudah tertagih tetapi nilainya belum, serta baris ditutup dan drop ship.
#[test]
fn get_items_from_order() -> Result<()> {
    setup!(_reg, ctx);
    let po: PurchaseOrder = submit(&mut ctx, order(&[("A", 1, 1000), ("B", 2, 500)]))?;
    let (one, two) = (po.items[0].base.name.clone(), po.items[1].base.name.clone());

    let picked = make_purchase_receipt(&mut ctx, &po.base.name, None, std::slice::from_ref(&two))?;
    assert_eq!(qtys(&picked), [Decimal::from(2)]);
    // baris yang sudah ada di draf tidak dipetakan dua kali
    let merged = make_purchase_receipt(&mut ctx, &po.base.name, Some(picked), &[])?;
    let refs: Vec<String> = lines(&merged)
        .iter()
        .map(|r| text(r, "purchase_order_item").to_string())
        .collect();
    assert_eq!(refs, [two.clone(), one.clone()]);
    assert_eq!(number(&merged, "total_qty"), Decimal::from(3));

    // lewat fungsi whitelist, `args` dikirim sebagai teks JSON
    let args = row(json!({"source_name": po.base.name,
        "args": json!({"filtered_children": [one]}).to_string()}))?;
    let path = format!("{PATH}.make_purchase_receipt");
    let via_api: Row = serde_json::from_value(frappe_core::method::execute(&mut ctx, &path, "POST", args)?)?;
    assert_eq!(qtys(&via_api), [Decimal::from(1)]);

    // qty baris pertama tertagih penuh dengan rate lebih rendah
    let invoice = get_mapped_purchase_invoice(&mut ctx, &po.base.name, None, std::slice::from_ref(&one))?;
    assert_eq!(qtys(&invoice), [Decimal::from(1)]);
    save::<PurchaseInvoice>(&mut ctx, with_value(invoice, 0, "rate", 400))?;
    // nilainya belum tertagih penuh, jadi barisnya tetap ikut dengan qty 0
    let next = get_mapped_purchase_invoice(&mut ctx, &po.base.name, None, &[])?;
    assert_eq!(qtys(&next), [Decimal::ZERO, Decimal::from(2)]);
    let again = get_mapped_purchase_invoice(&mut ctx, &po.base.name, Some(next), &[])?;
    assert_eq!(lines(&again).len(), 2);

    // baris yang ditutup tidak dipetakan; baris drop ship tidak diterima tetapi tetap bisa ditagih
    let item = "Purchase Order Item";
    frappe_core::store::set_value(ctx.store, item, &two, &[("closed", Value::from(1))])?;
    frappe_core::store::set_value(
        ctx.store,
        item,
        &one,
        &[("delivered_by_supplier", Value::from(1))],
    )?;
    let receipt = make_purchase_receipt(&mut ctx, &po.base.name, None, &[])?;
    assert!(lines(&receipt).is_empty());
    let invoice = get_mapped_purchase_invoice(&mut ctx, &po.base.name, None, &[])?;
    assert_eq!(qtys(&invoice), [Decimal::ZERO]);
    Ok(())
}

/// Order draf, order subkontrak, dan order yang tidak ada ditolak.
#[test]
fn unsupported_orders_are_rejected() -> Result<()> {
    setup!(_reg, ctx);
    let mut draft: PurchaseOrder = serde_json::from_value(order(&[("A", 1, 1000)]))?;
    document::insert(&mut ctx, &mut draft)?;
    let error = make_purchase_receipt(&mut ctx, &draft.base.name, None, &[]).expect_err("draf");
    assert!(error.to_string().contains("docstatus=1"), "{error}");
    let error = get_mapped_purchase_invoice(&mut ctx, &draft.base.name, None, &[]).expect_err("draf");
    assert!(error.to_string().contains("docstatus=1"), "{error}");

    // order subkontrak (mis. dibuat Python di database bersama) belum didukung
    ctx.store.insert(
        "Purchase Order",
        row(
            json!({"name": "PO-SUB", "docstatus": 1, "is_subcontracted": 1, "company": "_C",
            "supplier": "PT Sumber", "currency": "IDR", "conversion_rate": 1}),
        )?,
    )?;
    let error = make_purchase_receipt(&mut ctx, "PO-SUB", None, &[]).expect_err("subkontrak");
    assert!(error.to_string().contains("not supported yet"), "{error}");
    let error = get_mapped_purchase_invoice(&mut ctx, "PO-SUB", None, &[]).expect_err("subkontrak");
    assert!(error.to_string().contains("not supported yet"), "{error}");

    assert!(make_purchase_receipt(&mut ctx, "PO-TIDAK-ADA", None, &[]).is_err());
    Ok(())
}
