//! Purchase Receipt dan Delivery Note memakai mesin transaksi bersama: pajak valuasi masuk rate stok dan GL,
//! diskon dokumen di Delivery Note, HPP dari rate valuasi, dan Quality Inspection wajib.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};

use erp_stock::{DeliveryNote, LandedCostVoucher, PurchaseReceipt, mappers};
use frappe_core::meta::chrono::{Duration, NaiveDate, NaiveDateTime};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{
    CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, document, report, single, store, test_store,
};

/// Tes dijalankan bergantian: skema PostgreSQL yang dibuat paralel menghabiskan lock server.
static SCHEMA: Mutex<()> = Mutex::new(());

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    reg.load_json(erp_party::DOCTYPE_JSON)?;
    erp_stock_core::register(&mut reg)?;
    erp_stock::register(&mut reg)?;
    // child table Purchase Receipt yang DocType-nya milik crate akuntansi
    reg.load_json(&[
        include_str!("../../erp_accounts/doctypes/purchase_taxes_and_charges.json"),
        include_str!("../../erp_accounts/doctypes/purchase_receipt_item_supplied.json"),
    ])?;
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

fn insert(ctx: &mut Ctx<'_>, doctype: &str, v: Value) -> Result<()> {
    let mut r = row(v)?;
    r.entry("docstatus").or_insert(Value::from(0));
    ctx.store.insert(doctype, r)
}

fn fixtures(ctx: &mut Ctx<'_>) -> Result<()> {
    insert(
        ctx,
        "Company",
        json!({"name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR",
            "enable_perpetual_inventory": 1, "default_expense_account": "HPP - C",
            "stock_received_but_not_billed": "Belum Ditagih - C", "stock_adjustment_account": "Selisih - C",
            "cost_center": "Utama - C"}),
    )?;
    insert(
        ctx,
        "Fiscal Year",
        json!({"name": "2026", "year_start_date": "2026-01-01", "year_end_date": "2026-12-31", "disabled": 0}),
    )?;
    for (name, kind, report) in [
        ("Persediaan", "Stock", "Balance Sheet"),
        ("Belum Ditagih", "Stock Received But Not Billed", "Balance Sheet"),
        ("Ongkos", "Expenses Included In Valuation", "Profit and Loss"),
        ("HPP", "Cost of Goods Sold", "Profit and Loss"),
        ("Selisih", "Stock Adjustment", "Profit and Loss"),
    ] {
        insert(
            ctx,
            "Account",
            json!({"name": format!("{name} - C"), "account_name": name, "company": "_C", "is_group": 0,
                "report_type": report, "account_type": kind, "account_currency": "IDR", "lft": 0, "rgt": 0}),
        )?;
    }
    insert(
        ctx,
        "Cost Center",
        json!({"name": "Utama - C", "company": "_C", "is_group": 0}),
    )?;
    insert(
        ctx,
        "Warehouse",
        json!({"name": "Gudang - C", "company": "_C", "is_group": 0, "account": "Persediaan - C"}),
    )?;
    for (code, inspect) in [("A", 0), ("B", 1)] {
        insert(
            ctx,
            "Item",
            json!({"name": code, "item_code": code, "item_name": code, "is_stock_item": 1, "stock_uom": "Nos",
                "valuation_method": "Moving Average", "inspection_required_before_purchase": inspect}),
        )?;
    }
    Ok(())
}

macro_rules! setup {
    ($ctx:ident) => {
        let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
        let reg = registry()?;
        let mut store = test_store(&reg)?;
        let mut $ctx = Ctx::new(&mut *store, &reg, "Administrator");
        $ctx.clock = clock;
        fixtures(&mut $ctx)?;
        $ctx.flags.ignore_links = true; // pihak, UOM, dan mata uang tidak dibuat
    };
}

fn receipt(code: &str, taxes: Value) -> Result<PurchaseReceipt> {
    Ok(serde_json::from_value(
        json!({"company": "_C", "supplier": "PT Sumber", "naming_series": "MAT-PRE-.YYYY.-",
            "set_warehouse": "Gudang - C", "items": [{"item_code": code, "qty": 10, "rate": 1000}],
            "taxes": taxes}),
    )?)
}

fn number(row: &Row, key: &str) -> Decimal {
    row.get(key)
        .map_or(Decimal::ZERO, frappe_core::num::flt)
        .normalize()
}

/// Saldo (debit - kredit) akun yang tidak nol.
fn balances(ctx: &mut Ctx<'_>) -> Result<Vec<(&'static str, i64)>> {
    let mut out = Vec::new();
    for name in ["Persediaan", "Belum Ditagih", "Ongkos", "HPP", "Selisih"] {
        let account = format!("{name} - C");
        let value = ctx
            .store
            .find("GL Entry", &[("account", Value::from(account.as_str()))])?
            .iter()
            .map(|r| number(r, "debit") - number(r, "credit"))
            .sum::<Decimal>()
            .normalize();
        if !value.is_zero() {
            out.push((name, value.to_string().parse().expect("bulat")));
        }
    }
    Ok(out)
}

#[test]
fn valuation_tax_enters_stock_value_and_discounted_delivery() -> Result<()> {
    setup!(ctx);
    let mut pr = receipt(
        "A",
        json!([{"charge_type": "Actual", "category": "Valuation and Total", "add_deduct_tax": "Add",
            "account_head": "Ongkos - C", "description": "Ongkos kirim", "tax_amount": 500,
            "cost_center": "Utama - C"}]),
    )?;
    document::insert(&mut ctx, &mut pr)?;
    document::submit(&mut ctx, &mut pr)?;
    assert_eq!(
        (pr.net_total, pr.grand_total, pr.items[0].valuation_rate),
        (Decimal::from(10_000), Decimal::from(10_500), Decimal::from(1050))
    );
    assert_eq!(
        balances(&mut ctx)?,
        [
            ("Persediaan", 10_500),
            ("Belum Ditagih", -10_000),
            ("Ongkos", -500)
        ]
    );

    let mut dn: DeliveryNote = serde_json::from_value(json!({"company": "_C", "customer": "Budi",
        "naming_series": "MAT-DN-.YYYY.-", "set_warehouse": "Gudang - C", "selling_price_list": "Standard Selling",
        "apply_discount_on": "Grand Total",
        "additional_discount_percentage": 10, "items": [{"item_code": "A", "qty": 4, "rate": 1500}]}))?;
    document::insert(&mut ctx, &mut dn)?;
    document::submit(&mut ctx, &mut dn)?;
    let dn: DeliveryNote = document::get(&mut ctx, &dn.base.name)?;
    assert_eq!(
        (dn.net_total, dn.grand_total, dn.items[0].incoming_rate),
        (Decimal::from(5400), Decimal::from(5400), Decimal::from(1050))
    );
    assert_eq!(
        balances(&mut ctx)?,
        [
            ("Persediaan", 6300),
            ("Belum Ditagih", -10_000),
            ("Ongkos", -500),
            ("HPP", 4200)
        ]
    );

    let mut dn = dn;
    document::cancel(&mut ctx, &mut dn)?;
    let mut pr: PurchaseReceipt = document::get(&mut ctx, &pr.base.name)?;
    document::cancel(&mut ctx, &mut pr)?;
    assert_eq!(balances(&mut ctx)?, []);
    Ok(())
}

#[test]
fn receipt_requires_accepted_quality_inspection() -> Result<()> {
    setup!(ctx);
    let mut pr = receipt("B", json!([]))?;
    document::insert(&mut ctx, &mut pr)?;
    let name = pr.base.name.clone();
    let error = document::submit(&mut ctx, &mut pr).expect_err("tanpa inspeksi");
    assert_eq!(
        error.to_string(),
        "Row #1: Quality Inspection is required for Item B"
    );

    insert(
        &mut ctx,
        "Quality Inspection",
        json!({"name": "QI-1", "reference_type": "Purchase Receipt", "reference_name": name, "item_code": "B",
            "docstatus": 1, "status": "Rejected"}),
    )?;
    let mut pr: PurchaseReceipt = document::get(&mut ctx, &name)?;
    pr.items[0].quality_inspection = Some("QI-1".into());
    let error = document::submit(&mut ctx, &mut pr).expect_err("ditolak");
    assert_eq!(
        error.to_string(),
        "Row #1: Quality Inspection QI-1 was rejected for item B"
    );

    store::set_value(
        ctx.store,
        "Quality Inspection",
        "QI-1",
        &[("status", Value::from("Accepted"))],
    )?;
    let mut pr: PurchaseReceipt = document::get(&mut ctx, &name)?;
    pr.items[0].quality_inspection = Some("QI-1".into());
    document::submit(&mut ctx, &mut pr)?;
    assert_eq!(
        balances(&mut ctx)?,
        [("Persediaan", 10_000), ("Belum Ditagih", -10_000)]
    );
    Ok(())
}

#[test]
fn landed_cost_revalues_receipt_and_later_delivery() -> Result<()> {
    setup!(ctx);
    let mut pr = receipt("A", json!([]))?;
    document::insert(&mut ctx, &mut pr)?;
    document::submit(&mut ctx, &mut pr)?;
    let mut dn: DeliveryNote = serde_json::from_value(json!({"company": "_C", "customer": "Budi",
        "naming_series": "MAT-DN-.YYYY.-", "set_warehouse": "Gudang - C", "selling_price_list": "Standard Selling",
        "items": [{"item_code": "A", "qty": 4, "rate": 1500}]}))?;
    document::insert(&mut ctx, &mut dn)?;
    document::submit(&mut ctx, &mut dn)?;

    let mut voucher: LandedCostVoucher = serde_json::from_value(json!({"company": "_C",
        "naming_series": "MAT-LCV-.YYYY.-", "posting_date": "2026-12-22", "distribute_charges_based_on": "Amount",
        "purchase_receipts": [{"receipt_document_type": "Purchase Receipt", "receipt_document": pr.base.name}],
        "taxes": [{"expense_account": "Ongkos - C", "description": "Ongkos kirim", "amount": 500}]}))?;
    document::insert(&mut ctx, &mut voucher)?;
    assert_eq!(
        voucher.items[0].applicable_charges.normalize(),
        Decimal::from(500)
    );
    document::submit(&mut ctx, &mut voucher)?;
    let pr: PurchaseReceipt = document::get(&mut ctx, &pr.base.name)?;
    assert_eq!(pr.items[0].valuation_rate.normalize(), Decimal::from(1050));
    assert_eq!(
        balances(&mut ctx)?,
        [
            ("Persediaan", 6300),
            ("Belum Ditagih", -10_000),
            ("Ongkos", -500),
            ("HPP", 4200)
        ]
    );

    document::cancel(&mut ctx, &mut voucher)?;
    assert_eq!(
        balances(&mut ctx)?,
        [("Persediaan", 6000), ("Belum Ditagih", -10_000), ("HPP", 4000)]
    );
    Ok(())
}

fn receive(ctx: &mut Ctx<'_>, rate: i64) -> Result<PurchaseReceipt> {
    let mut pr = receipt("A", json!([]))?;
    pr.items[0].rate = Decimal::from(rate);
    document::insert(ctx, &mut pr)?;
    document::submit(ctx, &mut pr)?;
    Ok(pr)
}

fn field(ctx: &mut Ctx<'_>, doctype: &str, name: &str, key: &str) -> Result<String> {
    let row = store::get(ctx.store, doctype, name)?.unwrap_or_default();
    Ok(match row.get(key) {
        Some(Value::String(v)) => v.clone(),
        _ => number(&row, key).to_string(),
    })
}

/// Draf retur dari mapper, dengan qty baris pertama diganti.
fn draft_return<T: serde::de::DeserializeOwned>(mut draft: Row, qty: i64) -> Result<T> {
    let items = draft
        .get_mut("items")
        .and_then(Value::as_array_mut)
        .expect("items");
    items[0]["qty"] = json!(qty);
    Ok(serde_json::from_value(Value::Object(draft))?)
}

#[test]
fn purchase_and_sales_return_reverse_stock_at_original_rate() -> Result<()> {
    setup!(ctx);
    let first = receive(&mut ctx, 1000)?;
    let second = receive(&mut ctx, 2000)?;

    // retur 5 unit penerimaan pertama keluar pada 1000, bukan rata-rata 1500
    let draft = mappers::make_purchase_return(&mut ctx, &first.base.name)?;
    let mut back: PurchaseReceipt = draft_return(draft.clone(), -5)?;
    document::insert(&mut ctx, &mut back)?;
    document::submit(&mut ctx, &mut back)?;
    assert_eq!(
        balances(&mut ctx)?,
        [("Persediaan", 25_000), ("Belum Ditagih", -25_000)]
    );
    assert_eq!(
        field(&mut ctx, "Purchase Receipt", &back.base.name, "status")?,
        "Return"
    );
    assert_eq!(
        field(&mut ctx, "Purchase Receipt", &first.base.name, "per_returned")?,
        "50"
    );
    assert_eq!(
        field(
            &mut ctx,
            "Purchase Receipt Item",
            &first.items[0].base.name,
            "returned_qty"
        )?,
        "5"
    );
    let mut too_many: PurchaseReceipt = draft_return(draft.clone(), -6)?;
    let error = document::insert(&mut ctx, &mut too_many).expect_err("melebihi sisa");
    assert!(error.to_string().contains("Cannot return more than 5"), "{error}");
    let mut positive: PurchaseReceipt = draft_return(draft, 1)?;
    let error = document::insert(&mut ctx, &mut positive).expect_err("qty positif");
    assert!(error.to_string().contains("must be negative"), "{error}");

    // pengiriman 3 unit dari 15 (nilai 25.000) lalu diretur penuh
    let mut dn: DeliveryNote = serde_json::from_value(json!({"company": "_C", "customer": "Budi",
        "naming_series": "MAT-DN-.YYYY.-", "set_warehouse": "Gudang - C",
        "selling_price_list": "Standard Selling", "items": [{"item_code": "A", "qty": 3, "rate": 3000}]}))?;
    document::insert(&mut ctx, &mut dn)?;
    document::submit(&mut ctx, &mut dn)?;
    let draft = mappers::make_sales_return(&mut ctx, &dn.base.name)?;
    let mut taken_back: DeliveryNote = draft_return(draft, -3)?;
    document::insert(&mut ctx, &mut taken_back)?;
    document::submit(&mut ctx, &mut taken_back)?;
    assert_eq!(
        balances(&mut ctx)?,
        [("Persediaan", 25_000), ("Belum Ditagih", -25_000)]
    );
    assert_eq!(
        field(&mut ctx, "Delivery Note", &dn.base.name, "status")?,
        "Return Issued"
    );
    let error = mappers::make_sales_return(&mut ctx, &dn.base.name).expect_err("sudah diretur");
    assert!(error.to_string().contains("already been returned"), "{error}");

    document::cancel(&mut ctx, &mut taken_back)?;
    assert_eq!(
        field(&mut ctx, "Delivery Note", &dn.base.name, "status")?,
        "To Bill"
    );
    assert_eq!(
        balances(&mut ctx)?,
        [("Persediaan", 20_000), ("Belum Ditagih", -25_000), ("HPP", 5000)]
    );
    let mut dn: DeliveryNote = document::get(&mut ctx, &dn.base.name)?;
    document::cancel(&mut ctx, &mut dn)?;
    document::cancel(&mut ctx, &mut back)?;
    assert_eq!(
        balances(&mut ctx)?,
        [("Persediaan", 30_000), ("Belum Ditagih", -30_000)]
    );
    let mut second = second;
    document::cancel(&mut ctx, &mut second)?;
    Ok(())
}

#[test]
fn return_of_batch_item_takes_batch_from_original_row() -> Result<()> {
    setup!(ctx);
    single::set_value(
        &mut ctx,
        "Stock Settings",
        &[("enable_serial_and_batch_no_for_item", Value::from(1))],
    )?;
    insert(
        &mut ctx,
        "Item",
        json!({"name": "C", "item_code": "C", "item_name": "C", "is_stock_item": 1, "stock_uom": "Nos",
            "valuation_method": "FIFO", "has_batch_no": 1, "create_new_batch": 1,
            "batch_number_series": "BT-.####"}),
    )?;
    // sebagian: hanya batch baris asal yang diambil; penuh: isi bundle disalin
    for qty in [-4, -10] {
        let mut pr = receipt("C", json!([]))?;
        document::insert(&mut ctx, &mut pr)?;
        document::submit(&mut ctx, &mut pr)?;
        let original = bundle_entries(&mut ctx, &pr.items[0].base.name)?;
        let draft = mappers::make_purchase_return(&mut ctx, &pr.base.name)?;
        let mut back: PurchaseReceipt = draft_return(draft, qty)?;
        document::insert(&mut ctx, &mut back)?;
        document::submit(&mut ctx, &mut back)?;
        let taken = bundle_entries(&mut ctx, &back.items[0].base.name)?;
        assert_eq!(taken.len(), 1);
        assert_eq!(taken[0]["batch_no"], original[0]["batch_no"]);
        assert_eq!(number(&taken[0], "qty"), Decimal::from(qty));
    }
    assert_eq!(
        balances(&mut ctx)?,
        [("Persediaan", 6000), ("Belum Ditagih", -6000)]
    );
    Ok(())
}

/// Entri bundle yang tercatat di satu baris Purchase Receipt.
fn bundle_entries(ctx: &mut Ctx<'_>, detail: &str) -> Result<Vec<Row>> {
    let bundle = field(ctx, "Purchase Receipt Item", detail, "serial_and_batch_bundle")?;
    ctx.store
        .find("Serial and Batch Entry", &[("parent", Value::from(bundle))])
}

#[test]
fn trend_reports_sum_receipts_and_deliveries_per_period() -> Result<()> {
    setup!(ctx);
    let mut pr = receipt("A", json!([]))?;
    document::insert(&mut ctx, &mut pr)?;
    document::submit(&mut ctx, &mut pr)?;
    let mut dn: DeliveryNote = serde_json::from_value(json!({"company": "_C", "customer": "Budi",
        "naming_series": "MAT-DN-.YYYY.-", "set_warehouse": "Gudang - C", "selling_price_list": "Standard Selling",
        "items": [{"item_code": "A", "qty": 4, "rate": 1500}]}))?;
    document::insert(&mut ctx, &mut dn)?;
    document::submit(&mut ctx, &mut dn)?;

    let run = |ctx: &mut Ctx<'_>, name: &str, filters: Value| -> Result<report::ReportResult> {
        report::run(ctx, name, &row(filters)?)
    };
    let delivered = run(
        &mut ctx,
        "Delivery Note Trends",
        json!({"company": "_C", "fiscal_year": "2026", "based_on": "Item", "period": "Quarterly",
            "group_by": "Customer"}),
    )?;
    let shown = |line: &Row, key: &str| line.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    let names: Vec<(String, String)> = delivered
        .result
        .iter()
        .map(|r| (shown(r, "item"), shown(r, "customer")))
        .collect();
    let expected = [("A", ""), ("", "Budi"), ("'Total'", "")].map(|(a, b)| (a.to_string(), b.to_string()));
    assert_eq!(names, expected);
    let total = &delivered.result[2];
    assert_eq!(number(total, "oct_dec_(qty)"), Decimal::from(4));
    assert_eq!(number(total, "total(amt)"), Decimal::from(6000));
    assert!(delivered.result[0]["jan_mar_(qty)"].is_null());

    let received = run(
        &mut ctx,
        "Purchase Receipt Trends",
        json!({"company": "_C", "based_on": "Item", "period": "Yearly"}),
    )?;
    let line = &received.result[0];
    assert_eq!(number(line, "2026_(qty)"), Decimal::from(10));
    assert_eq!(number(line, "total(amt)"), Decimal::from(10_000));
    let chart = received.chart.expect("chart");
    assert_eq!(chart["data"]["labels"], json!(["A"]));
    Ok(())
}

#[test]
fn provisional_accounting_books_non_stock_items() -> Result<()> {
    setup!(ctx);
    insert(
        &mut ctx,
        "Account",
        json!({"name": "Sementara - C", "account_name": "Sementara", "company": "_C", "is_group": 0,
            "report_type": "Balance Sheet", "root_type": "Liability", "account_currency": "IDR",
            "lft": 0, "rgt": 0}),
    )?;
    store::set_value(
        ctx.store,
        "Company",
        "_C",
        &[(
            "enable_provisional_accounting_for_non_stock_items",
            Value::from(1),
        )],
    )?;
    insert(
        &mut ctx,
        "Item",
        json!({"name": "JASA", "item_code": "JASA", "item_name": "JASA", "is_stock_item": 0,
            "stock_uom": "Nos"}),
    )?;
    let mut missing = receipt("JASA", json!([]))?;
    let error = document::insert(&mut ctx, &mut missing).expect_err("akun sementara wajib");
    assert!(
        error.to_string().contains("Default Provisional Account"),
        "{error}"
    );

    store::set_value(
        ctx.store,
        "Company",
        "_C",
        &[("default_provisional_account", Value::from("Sementara - C"))],
    )?;
    let mut pr = receipt("JASA", json!([]))?;
    document::insert(&mut ctx, &mut pr)?;
    document::submit(&mut ctx, &mut pr)?;
    let entries = ctx
        .store
        .find("GL Entry", &[("voucher_no", Value::from(pr.base.name.as_str()))])?;
    let mut booked: Vec<(String, Decimal)> = entries
        .iter()
        .map(|e| {
            let account = e.get("account").and_then(Value::as_str).unwrap_or("").to_string();
            (account, number(e, "debit") - number(e, "credit"))
        })
        .collect();
    booked.sort();
    assert_eq!(
        booked,
        [
            ("HPP - C".to_string(), Decimal::from(10_000)),
            ("Sementara - C".to_string(), Decimal::from(-10_000))
        ]
    );
    document::cancel(&mut ctx, &mut pr)?;
    Ok(())
}

fn stock_of(ctx: &mut Ctx<'_>, warehouse: &str) -> Result<Decimal> {
    let filters = [
        ("item_code", Value::from("A")),
        ("warehouse", Value::from(warehouse)),
    ];
    Ok(ctx
        .store
        .find("Bin", &filters)?
        .iter()
        .map(|b| number(b, "actual_qty"))
        .sum::<Decimal>()
        .normalize())
}

/// Saldo (debit - kredit) satu akun.
fn balance_of(ctx: &mut Ctx<'_>, account: &str) -> Result<Decimal> {
    Ok(ctx
        .store
        .find("GL Entry", &[("account", Value::from(account))])?
        .iter()
        .map(|r| number(r, "debit") - number(r, "credit"))
        .sum::<Decimal>()
        .normalize())
}

#[test]
fn internal_transfer_moves_stock_at_its_outgoing_value() -> Result<()> {
    setup!(ctx);
    for (warehouse, account) in [("Transit - C", "Transit Stok - C"), ("Toko - C", "Toko Stok - C")] {
        insert(
            &mut ctx,
            "Account",
            json!({"name": account, "account_name": account, "company": "_C", "is_group": 0,
                "report_type": "Balance Sheet", "account_type": "Stock", "account_currency": "IDR", "lft": 0,
                "rgt": 0}),
        )?;
        insert(
            &mut ctx,
            "Warehouse",
            json!({"name": warehouse, "company": "_C", "is_group": 0, "account": account}),
        )?;
    }
    insert(
        &mut ctx,
        "Price List",
        json!({"name": "Standard Selling", "price_list_name": "Standard Selling", "enabled": 1, "buying": 1,
            "selling": 1, "currency": "IDR"}),
    )?;
    // pihak yang tercatat memicu nilai bawaan dan Pricing Rule, yang butuh Item Group
    store::set_value(ctx.store, "Item", "A", &[("item_group", Value::from("Barang"))])?;
    insert(
        &mut ctx,
        "Customer",
        json!({"name": "Cabang", "customer_name": "Cabang", "is_internal_customer": 1,
            "represents_company": "_C"}),
    )?;
    insert(
        &mut ctx,
        "Supplier",
        json!({"name": "Pusat", "supplier_name": "Pusat", "is_internal_supplier": 1,
            "represents_company": "_C"}),
    )?;
    let mut bought = receipt("A", json!([]))?;
    document::insert(&mut ctx, &mut bought)?;
    document::submit(&mut ctx, &mut bought)?;

    let delivery = |target: Value| -> Result<DeliveryNote> {
        Ok(serde_json::from_value(
            json!({"company": "_C", "customer": "Cabang",
            "naming_series": "MAT-DN-.YYYY.-", "set_warehouse": "Gudang - C",
            "selling_price_list": "Standard Selling",
            "items": [{"item_code": "A", "qty": 4, "rate": 1500, "target_warehouse": target}]}),
        )?)
    };
    let mut without_target = delivery(Value::Null)?;
    let error = document::insert(&mut ctx, &mut without_target).expect_err("tanpa gudang tujuan");
    assert!(
        error.to_string().contains("Target Warehouse is mandatory"),
        "{error}"
    );

    let mut dn = delivery(json!("Transit - C"))?;
    document::insert(&mut ctx, &mut dn)?;
    document::submit(&mut ctx, &mut dn)?;
    let dn: DeliveryNote = document::get(&mut ctx, &dn.base.name)?;
    assert_eq!(dn.items[0].incoming_rate, Decimal::from(1000));
    assert_eq!(
        (
            stock_of(&mut ctx, "Gudang - C")?,
            stock_of(&mut ctx, "Transit - C")?
        ),
        (Decimal::from(6), Decimal::from(4))
    );
    assert_eq!(
        (
            balance_of(&mut ctx, "Persediaan - C")?,
            balance_of(&mut ctx, "Transit Stok - C")?,
            balance_of(&mut ctx, "HPP - C")?
        ),
        (Decimal::from(6000), Decimal::from(4000), Decimal::ZERO)
    );

    let draft = mappers::make_inter_company_purchase_receipt(&mut ctx, &dn.base.name)?;
    let mut draft = Value::Object(draft);
    draft["naming_series"] = json!("MAT-PRE-.YYYY.-");
    draft["items"][0]["warehouse"] = json!("Toko - C");
    let mut received: PurchaseReceipt = serde_json::from_value(draft.clone())?;
    document::insert(&mut ctx, &mut received)?;
    document::submit(&mut ctx, &mut received)?;
    // rate mengikuti nilai keluar, bukan harga jual di Delivery Note
    assert_eq!(received.items[0].rate, Decimal::from(1000));
    assert_eq!(
        (
            stock_of(&mut ctx, "Transit - C")?,
            stock_of(&mut ctx, "Toko - C")?
        ),
        (Decimal::ZERO, Decimal::from(4))
    );
    assert_eq!(
        (
            balance_of(&mut ctx, "Transit Stok - C")?,
            balance_of(&mut ctx, "Toko Stok - C")?,
            balance_of(&mut ctx, "Belum Ditagih - C")?
        ),
        (Decimal::ZERO, Decimal::from(4000), Decimal::from(-10_000))
    );

    let error = mappers::make_inter_company_purchase_receipt(&mut ctx, &dn.base.name)
        .expect_err("sudah diterima semua");
    assert!(error.to_string().contains("already been received"), "{error}");
    let mut again: PurchaseReceipt = serde_json::from_value(draft)?;
    document::insert(&mut ctx, &mut again)?;
    let error = document::submit(&mut ctx, &mut again).expect_err("lebih dari yang dikirim");
    assert!(
        error.to_string().contains("cannot be received in more than"),
        "{error}"
    );

    let mut received: PurchaseReceipt = document::get(&mut ctx, &received.base.name)?;
    document::cancel(&mut ctx, &mut received)?;
    let mut dn: DeliveryNote = document::get(&mut ctx, &dn.base.name)?;
    document::cancel(&mut ctx, &mut dn)?;
    assert_eq!(
        (
            stock_of(&mut ctx, "Gudang - C")?,
            stock_of(&mut ctx, "Transit - C")?
        ),
        (Decimal::from(10), Decimal::ZERO)
    );
    assert_eq!(balance_of(&mut ctx, "Persediaan - C")?, Decimal::from(10_000));
    assert_eq!(balance_of(&mut ctx, "Transit Stok - C")?, Decimal::ZERO);
    Ok(())
}

#[test]
fn partial_purchase_return_takes_back_its_share_of_valuation_charges() -> Result<()> {
    setup!(ctx);
    let mut pr = receipt(
        "A",
        json!([{"charge_type": "Actual", "category": "Valuation and Total", "add_deduct_tax": "Add",
            "account_head": "Ongkos - C", "description": "Ongkos kirim", "tax_amount": 500,
            "cost_center": "Utama - C"}]),
    )?;
    document::insert(&mut ctx, &mut pr)?;
    document::submit(&mut ctx, &mut pr)?;
    let draft = mappers::make_purchase_return(&mut ctx, &pr.base.name)?;
    let mut back: PurchaseReceipt = draft_return(draft, -5)?;
    document::insert(&mut ctx, &mut back)?;
    document::submit(&mut ctx, &mut back)?;
    assert_eq!(
        frappe_core::num::flt(&back.taxes[0]["tax_amount"]),
        Decimal::from(-250)
    );
    assert_eq!(
        balances(&mut ctx)?,
        [("Persediaan", 5250), ("Belum Ditagih", -5000), ("Ongkos", -250)]
    );
    Ok(())
}
