//! Stock Entry: penerimaan, pengeluaran, dan transfer dengan Stock Ledger, Bin, dan GL perpetual inventory.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};

use erp_stock::{MaterialRequest, PickList, StockEntry};
use frappe_core::meta::chrono::{Duration, NaiveDate, NaiveDateTime};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, document, test_store};

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    erp_stock::register(&mut reg)?;
    reg.load_json(&[
        include_str!("../../erp_selling/doctypes/sales_order.json"),
        include_str!("../../erp_selling/doctypes/sales_order_item.json"),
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

fn fixtures(ctx: &mut Ctx<'_>) -> Result<()> {
    let company = json!({"name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR",
        "enable_perpetual_inventory": 1, "stock_adjustment_account": "Selisih - C",
        "cost_center": "Utama - C", "docstatus": 0});
    ctx.store.insert("Company", row(company)?)?;
    ctx.store.insert(
        "Fiscal Year",
        row(
            json!({"name": "2026", "year_start_date": "2026-01-01", "year_end_date": "2026-12-31",
            "disabled": 0, "docstatus": 0}),
        )?,
    )?;
    for (name, kind, report) in [
        ("Persediaan", "Stock", "Balance Sheet"),
        ("Persediaan Cabang", "Stock", "Balance Sheet"),
        ("Selisih", "Stock Adjustment", "Profit and Loss"),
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
    for (name, account) in [
        ("Gudang - C", "Persediaan - C"),
        ("Cabang - C", "Persediaan Cabang - C"),
    ] {
        ctx.store.insert(
            "Warehouse",
            row(json!({"name": name, "company": "_C", "is_group": 0, "account": account, "docstatus": 0}))?,
        )?;
    }
    ctx.store.insert(
        "Item",
        row(
            json!({"name": "A", "item_code": "A", "item_name": "Barang A", "is_stock_item": 1,
            "stock_uom": "Nos", "valuation_method": "FIFO", "docstatus": 0}),
        )?,
    )?;
    Ok(())
}

/// Di PostgreSQL setiap tes membuat skema besar; bergantian agar tabel lock server tidak habis. Dideklarasikan
/// sebelum store sehingga dilepas sesudah skema dihapus.
static SCHEMA: Mutex<()> = Mutex::new(());

macro_rules! setup {
    ($ctx:ident) => {
        let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
        let reg = registry()?;
        let mut store = test_store(&reg)?;
        let mut $ctx = Ctx::new(&mut *store, &reg, "Administrator");
        $ctx.clock = clock;
        fixtures(&mut $ctx)?;
        $ctx.flags.ignore_links = true; // UOM dan Stock Entry Type tidak dibuat
    };
}

fn entry(purpose: &str, item: Value) -> Result<StockEntry> {
    Ok(serde_json::from_value(
        json!({"purpose": purpose, "stock_entry_type": purpose, "company": "_C",
        "naming_series": "MAT-STE-.YYYY.-", "items": [item]}),
    )?)
}

fn submit(ctx: &mut Ctx<'_>, purpose: &str, item: Value) -> Result<StockEntry> {
    let mut doc = entry(purpose, item)?;
    document::insert(ctx, &mut doc)?;
    document::submit(ctx, &mut doc)?;
    Ok(doc)
}

fn number(row: &Row, key: &str) -> Decimal {
    row.get(key)
        .map_or(Decimal::ZERO, frappe_core::num::flt)
        .normalize()
}

/// Saldo GL (debit - kredit) sebuah akun.
fn balance(ctx: &mut Ctx<'_>, account: &str) -> Result<Decimal> {
    Ok(ctx
        .store
        .find("GL Entry", &[("account", Value::from(account))])?
        .iter()
        .map(|r| number(r, "debit") - number(r, "credit"))
        .sum::<Decimal>()
        .normalize())
}

fn bin(ctx: &mut Ctx<'_>, warehouse: &str) -> Result<(Decimal, Decimal)> {
    let rows = ctx.store.find("Bin", &[("warehouse", Value::from(warehouse))])?;
    Ok((number(&rows[0], "actual_qty"), number(&rows[0], "stock_value")))
}

fn dec(v: i64) -> Decimal {
    Decimal::from(v)
}

#[test]
fn receipt_issue_transfer_cancel() -> Result<()> {
    setup!(ctx);
    let receipt = |qty: i64, rate: i64| json!({"item_code": "A", "qty": qty, "basic_rate": rate, "t_warehouse": "Gudang - C"});
    let first = submit(&mut ctx, "Material Receipt", receipt(10, 100))?;
    assert_eq!(first.base.name, "MAT-STE-2026-00001");
    assert_eq!(
        (first.total_incoming_value, first.value_difference),
        (dec(1000), dec(1000))
    );
    submit(&mut ctx, "Material Receipt", receipt(10, 200))?;
    assert_eq!(bin(&mut ctx, "Gudang - C")?, (dec(20), dec(3000)));
    assert_eq!(balance(&mut ctx, "Persediaan - C")?, dec(3000));
    assert_eq!(balance(&mut ctx, "Selisih - C")?, dec(-3000));

    // pengeluaran FIFO: 10@100 + 2@200
    let issue = submit(
        &mut ctx,
        "Material Issue",
        json!({"item_code": "A", "qty": 12, "s_warehouse": "Gudang - C"}),
    )?;
    let saved: StockEntry = document::get(&mut ctx, &issue.base.name)?;
    assert_eq!(saved.total_outgoing_value, dec(1400));
    assert_eq!(saved.items[0].amount, dec(1400));
    assert_eq!(bin(&mut ctx, "Gudang - C")?, (dec(8), dec(1600)));
    assert_eq!(balance(&mut ctx, "Persediaan - C")?, dec(1600));

    // transfer memindahkan nilai antar akun persediaan
    let mut transfer = submit(
        &mut ctx,
        "Material Transfer",
        json!({"item_code": "A", "qty": 3, "s_warehouse": "Gudang - C", "t_warehouse": "Cabang - C"}),
    )?;
    assert_eq!(bin(&mut ctx, "Gudang - C")?, (dec(5), dec(1000)));
    assert_eq!(bin(&mut ctx, "Cabang - C")?, (dec(3), dec(600)));
    assert_eq!(balance(&mut ctx, "Persediaan - C")?, dec(1000));
    assert_eq!(balance(&mut ctx, "Persediaan Cabang - C")?, dec(600));
    assert_eq!(balance(&mut ctx, "Selisih - C")?, dec(-1600));

    document::cancel(&mut ctx, &mut transfer)?;
    assert_eq!(bin(&mut ctx, "Gudang - C")?, (dec(8), dec(1600)));
    assert_eq!(bin(&mut ctx, "Cabang - C")?, (dec(0), dec(0)));
    assert_eq!(balance(&mut ctx, "Persediaan - C")?, dec(1600));
    assert_eq!(balance(&mut ctx, "Persediaan Cabang - C")?, dec(0));

    // stok kurang: tidak ada yang tersimpan
    let mut short = entry(
        "Material Issue",
        json!({"item_code": "A", "qty": 100, "s_warehouse": "Gudang - C"}),
    )?;
    document::insert(&mut ctx, &mut short)?;
    let error = document::submit(&mut ctx, &mut short).expect_err("stok kurang");
    assert!(
        error.to_string().starts_with("92 units of Item A needed"),
        "{error}"
    );
    assert_eq!(bin(&mut ctx, "Gudang - C")?, (dec(8), dec(1600)));
    Ok(())
}

/// Faktor satuan diambil dari tabel UOM Item, bukan dari kiriman klien.
#[test]
fn alternate_uom_uses_item_factor() -> Result<()> {
    setup!(ctx);
    let line = |uom: &str| {
        json!({"item_code": "A", "qty": 2, "uom": uom, "conversion_factor": 5,
        "basic_rate": 10, "t_warehouse": "Gudang - C"})
    };
    let mut unknown = entry("Material Receipt", line("Box"))?;
    let error = document::insert(&mut ctx, &mut unknown).expect_err("tanpa faktor");
    assert_eq!(
        error.to_string(),
        "UOM Conversion factor for Box is not set in Item A"
    );
    ctx.store.insert(
        "UOM Conversion Detail",
        row(
            json!({"name": "u-box", "parent": "A", "parenttype": "Item", "parentfield": "uoms", "uom": "Box",
            "conversion_factor": 12, "docstatus": 0}),
        )?,
    )?;
    submit(&mut ctx, "Material Receipt", line("Box"))?;
    assert_eq!(bin(&mut ctx, "Gudang - C")?.0, dec(24));
    Ok(())
}

#[test]
fn validation() -> Result<()> {
    setup!(ctx);
    for (purpose, item, expected) in [
        (
            "Material Receipt",
            json!({"item_code": "A", "qty": 1}),
            "Target Warehouse is required for item A",
        ),
        (
            "Material Transfer",
            json!({"item_code": "A", "qty": 1, "s_warehouse": "Gudang - C", "t_warehouse": "Gudang - C"}),
            "Row #1: Source and Target Warehouse cannot be the same for Material Transfer",
        ),
        (
            "Material Receipt",
            json!({"item_code": "A", "qty": 0, "t_warehouse": "Gudang - C"}),
            "Row #1: Quantity for Item A cannot be zero",
        ),
        (
            "Disassemble",
            json!({"item_code": "A", "qty": 1}),
            "Stock Entry purpose Disassemble is not supported yet",
        ),
    ] {
        let mut doc = entry(purpose, item)?;
        let error = document::insert(&mut ctx, &mut doc).expect_err("harus gagal");
        assert_eq!(error.to_string(), expected);
    }
    Ok(())
}

/// Entri mundur mengubah harga pokok pengeluaran dan transfer sesudahnya: rate baris, saldo gudang tujuan, dan GL
/// di-repost.
#[test]
fn backdated_entries_repost_issues() -> Result<()> {
    setup!(ctx);
    let on = |purpose: &str, day: u32, item: Value| -> Result<StockEntry> {
        let mut doc = entry(purpose, item)?;
        doc.set_posting_time = true;
        doc.posting_date = NaiveDate::from_ymd_opt(2026, 6, day);
        doc.posting_time = Some(Default::default());
        Ok(doc)
    };
    let post = |ctx: &mut Ctx<'_>, mut doc: StockEntry| -> Result<StockEntry> {
        document::insert(ctx, &mut doc)?;
        document::submit(ctx, &mut doc)?;
        Ok(doc)
    };
    let receipt =
        |rate: i64| json!({"item_code": "A", "qty": 10, "basic_rate": rate, "t_warehouse": "Gudang - C"});
    let mut first = post(&mut ctx, on("Material Receipt", 10, receipt(100))?)?;
    let issue = json!({"item_code": "A", "qty": 5, "s_warehouse": "Gudang - C"});
    let issue = post(&mut ctx, on("Material Issue", 20, issue)?)?;
    assert_eq!(balance(&mut ctx, "Selisih - C")?, dec(-500));

    // penerimaan lebih murah bertanggal sebelumnya: pengeluaran kini memakai rate 50
    let mut cheap = post(&mut ctx, on("Material Receipt", 5, receipt(50))?)?;
    let saved: StockEntry = document::get(&mut ctx, &issue.base.name)?;
    assert_eq!(
        (saved.items[0].amount, saved.total_outgoing_value),
        (dec(250), dec(250))
    );
    assert_eq!(bin(&mut ctx, "Gudang - C")?, (dec(15), dec(1250)));
    assert_eq!(balance(&mut ctx, "Persediaan - C")?, dec(1250));
    assert_eq!(balance(&mut ctx, "Selisih - C")?, dec(-1250));

    // membatalkannya mengembalikan nilai lama
    document::cancel(&mut ctx, &mut cheap)?;
    assert_eq!(balance(&mut ctx, "Persediaan - C")?, dec(500));
    assert_eq!(balance(&mut ctx, "Selisih - C")?, dec(-500));

    // pembatalan yang membuat stok negatif tetap ditolak
    let error = document::cancel(&mut ctx, &mut first).expect_err("pengeluaran bergantung pada penerimaan");
    assert!(error.to_string().contains("units of Item A needed"), "{error}");

    // transfer dan pengeluaran dari gudang tujuan ikut berubah oleh entri mundur
    let transfer =
        json!({"item_code": "A", "qty": 2, "s_warehouse": "Gudang - C", "t_warehouse": "Cabang - C"});
    let transfer = post(&mut ctx, on("Material Transfer", 25, transfer)?)?;
    let used = json!({"item_code": "A", "qty": 1, "s_warehouse": "Cabang - C"});
    let used = post(&mut ctx, on("Material Issue", 26, used)?)?;
    assert_eq!(bin(&mut ctx, "Cabang - C")?, (dec(1), dec(100)));
    let mut early = post(&mut ctx, on("Material Receipt", 1, receipt(10))?)?;
    assert_eq!(bin(&mut ctx, "Gudang - C")?, (dec(13), dec(1030)));
    assert_eq!(bin(&mut ctx, "Cabang - C")?, (dec(1), dec(10)));
    assert_eq!(balance(&mut ctx, "Persediaan - C")?, dec(1030));
    assert_eq!(balance(&mut ctx, "Persediaan Cabang - C")?, dec(10));
    assert_eq!(balance(&mut ctx, "Selisih - C")?, dec(-1040));
    let saved: StockEntry = document::get(&mut ctx, &transfer.base.name)?;
    assert_eq!(
        (saved.items[0].basic_rate, saved.total_incoming_value),
        (dec(10), dec(20))
    );
    let saved: StockEntry = document::get(&mut ctx, &used.base.name)?;
    assert_eq!(saved.total_outgoing_value, dec(10));

    // membatalkannya mengembalikan rate di kedua gudang
    document::cancel(&mut ctx, &mut early)?;
    assert_eq!(bin(&mut ctx, "Gudang - C")?, (dec(3), dec(300)));
    assert_eq!(bin(&mut ctx, "Cabang - C")?, (dec(1), dec(100)));
    assert_eq!(balance(&mut ctx, "Persediaan - C")?, dec(300));
    assert_eq!(balance(&mut ctx, "Persediaan Cabang - C")?, dec(100));
    Ok(())
}

/// Biaya tambahan masuk ke nilai stok, dikredit ke akun biayanya, dan tetap menempel saat transfer di-repost.
#[test]
fn additional_costs_are_capitalised() -> Result<()> {
    setup!(ctx);
    ctx.store.insert(
        "Account",
        row(
            json!({"name": "Biaya - C", "account_name": "Biaya", "company": "_C", "is_group": 0,
            "report_type": "Profit and Loss", "account_type": "Expense Account", "account_currency": "IDR",
            "docstatus": 0, "lft": 0, "rgt": 0}),
        )?,
    )?;
    let with_cost = |purpose: &str, day: u32, item: Value, cost: i64| -> Result<StockEntry> {
        let mut doc: StockEntry = serde_json::from_value(
            json!({"purpose": purpose, "stock_entry_type": purpose,
            "company": "_C", "naming_series": "MAT-STE-.YYYY.-", "items": [item],
            "additional_costs": [{"expense_account": "Biaya - C", "description": "Ongkos", "amount": cost}]}),
        )?;
        doc.set_posting_time = true;
        doc.posting_date = NaiveDate::from_ymd_opt(2026, 6, day);
        doc.posting_time = Some(Default::default());
        Ok(doc)
    };
    let post = |ctx: &mut Ctx<'_>, mut doc: StockEntry| -> Result<StockEntry> {
        document::insert(ctx, &mut doc)?;
        document::submit(ctx, &mut doc)?;
        Ok(doc)
    };
    let receipt =
        |rate: i64| json!({"item_code": "A", "qty": 10, "basic_rate": rate, "t_warehouse": "Gudang - C"});
    let received = post(&mut ctx, with_cost("Material Receipt", 10, receipt(100), 100)?)?;
    let saved: StockEntry = document::get(&mut ctx, &received.base.name)?;
    assert_eq!(
        (
            saved.total_additional_costs,
            saved.items[0].valuation_rate,
            saved.total_incoming_value
        ),
        (dec(100), dec(110), dec(1100))
    );
    assert_eq!(bin(&mut ctx, "Gudang - C")?, (dec(10), dec(1100)));
    assert_eq!(balance(&mut ctx, "Persediaan - C")?, dec(1100));
    assert_eq!(balance(&mut ctx, "Selisih - C")?, dec(-1000));
    assert_eq!(balance(&mut ctx, "Biaya - C")?, dec(-100));

    let transfer =
        json!({"item_code": "A", "qty": 5, "s_warehouse": "Gudang - C", "t_warehouse": "Cabang - C"});
    let mut moved = post(&mut ctx, with_cost("Material Transfer", 20, transfer, 50)?)?;
    assert_eq!(bin(&mut ctx, "Cabang - C")?, (dec(5), dec(600)));
    assert_eq!(balance(&mut ctx, "Persediaan Cabang - C")?, dec(600));
    assert_eq!(balance(&mut ctx, "Biaya - C")?, dec(-150));

    // penerimaan lebih awal bertanggal mundur: rate masuk tujuan = rate keluar baru + biaya per unit
    let early = json!({"item_code": "A", "qty": 10, "basic_rate": 50, "t_warehouse": "Gudang - C"});
    let mut cheap = entry("Material Receipt", early)?;
    cheap.set_posting_time = true;
    cheap.posting_date = NaiveDate::from_ymd_opt(2026, 6, 1);
    cheap.posting_time = Some(Default::default());
    post(&mut ctx, cheap)?;
    assert_eq!(bin(&mut ctx, "Cabang - C")?, (dec(5), dec(300)));
    assert_eq!(balance(&mut ctx, "Persediaan Cabang - C")?, dec(300));

    document::cancel(&mut ctx, &mut moved)?;
    assert_eq!(bin(&mut ctx, "Cabang - C")?, (dec(0), dec(0)));
    assert_eq!(balance(&mut ctx, "Biaya - C")?, dec(-100));
    Ok(())
}

/// Item Standard Cost: stok selalu senilai rate standar, selisih penerimaan dan produksi ke akun varians,
/// perubahan rate merevaluasi lewat Stock Reconciliation, entri mundur sebelum revaluasi ditolak.
#[test]
fn standard_cost_items_are_valued_at_the_standard_rate() -> Result<()> {
    setup!(ctx);
    for name in ["PPV", "Varians"] {
        ctx.store.insert(
            "Account",
            row(
                json!({"name": format!("{name} - C"), "account_name": name, "company": "_C", "is_group": 0,
                "report_type": "Profit and Loss", "account_type": "Expense Account", "account_currency": "IDR",
                "docstatus": 0, "lft": 0, "rgt": 0}),
            )?,
        )?;
    }
    frappe_core::store::set_value(
        ctx.store,
        "Company",
        "_C",
        &[
            ("default_purchase_price_variance_account", Value::from("PPV - C")),
            (
                "default_manufacturing_variance_account",
                Value::from("Varians - C"),
            ),
        ],
    )?;
    ctx.store.insert(
        "Item",
        row(
            json!({"name": "S", "item_code": "S", "item_name": "Standar", "is_stock_item": 1,
            "stock_uom": "Nos", "valuation_method": "Standard Cost", "docstatus": 0}),
        )?,
    )?;
    let standard = |ctx: &mut Ctx<'_>, rate: i64, date: &str| -> Result<erp_stock::ItemStandardCost> {
        let mut doc: erp_stock::ItemStandardCost = serde_json::from_value(json!({"item_code": "S",
            "company": "_C", "naming_series": "ISC-.YYYY.-", "standard_rate": rate, "effective_date": date}))?;
        document::insert(ctx, &mut doc)?;
        document::submit(ctx, &mut doc)?;
        Ok(doc)
    };
    let receive = json!({"item_code": "S", "qty": 10, "basic_rate": 120, "t_warehouse": "Gudang - C"});
    let dated = |purpose: &str, day: u32, item: Value| -> Result<StockEntry> {
        let mut doc = entry(purpose, item)?;
        doc.set_posting_time = true;
        doc.posting_date = NaiveDate::from_ymd_opt(2026, 12, day);
        doc.posting_time = Some(Default::default());
        Ok(doc)
    };
    let post = |ctx: &mut Ctx<'_>, mut doc: StockEntry| -> Result<StockEntry> {
        document::insert(ctx, &mut doc)?;
        document::submit(ctx, &mut doc)?;
        Ok(doc)
    };
    let error = post(&mut ctx, dated("Material Receipt", 15, receive.clone())?).expect_err("belum ada rate");
    assert!(
        error.to_string().contains("No Standard Valuation Rate"),
        "{error}"
    );

    standard(&mut ctx, 100, "2026-12-01")?;
    post(&mut ctx, dated("Material Receipt", 15, receive.clone())?)?;
    assert_eq!(bin(&mut ctx, "Gudang - C")?, (dec(10), dec(1000)));
    assert_eq!(balance(&mut ctx, "Persediaan - C")?, dec(1000));
    assert_eq!(balance(&mut ctx, "PPV - C")?, dec(200));
    assert_eq!(balance(&mut ctx, "Selisih - C")?, dec(-1200));
    let issue = json!({"item_code": "S", "qty": 4, "s_warehouse": "Gudang - C"});
    let issue = post(&mut ctx, dated("Material Issue", 16, issue)?)?;
    let saved: StockEntry = document::get(&mut ctx, &issue.base.name)?;
    assert_eq!(saved.total_outgoing_value, dec(400));

    // rate baru: stok di tangan direvaluasi
    let mut change = standard(&mut ctx, 150, "2026-12-22")?;
    let saved: erp_stock::ItemStandardCost = document::get(&mut ctx, &change.base.name)?;
    assert!(saved.revaluation_entry.is_some());
    assert_eq!(bin(&mut ctx, "Gudang - C")?, (dec(6), dec(900)));
    assert_eq!(balance(&mut ctx, "Persediaan - C")?, dec(900));

    // sebelum revaluasi tidak boleh
    let mut early = dated("Material Receipt", 10, receive)?;
    document::insert(&mut ctx, &mut early)?;
    let error = document::submit(&mut ctx, &mut early).expect_err("sebelum revaluasi");
    assert!(error.to_string().contains("it is before 2026-12-22"), "{error}");

    document::cancel(&mut ctx, &mut change)?;
    assert_eq!(bin(&mut ctx, "Gudang - C")?, (dec(6), dec(600)));
    assert_eq!(balance(&mut ctx, "Persediaan - C")?, dec(600));

    // produksi: barang jadi senilai standar, selisih bahan ke varians
    submit(
        &mut ctx,
        "Material Receipt",
        json!({"item_code": "A", "qty": 1, "basic_rate": 130, "t_warehouse": "Gudang - C"}),
    )?;
    let mut repack: StockEntry = serde_json::from_value(json!({"purpose": "Repack",
        "stock_entry_type": "Repack", "company": "_C", "naming_series": "MAT-STE-.YYYY.-",
        "items": [{"item_code": "A", "qty": 1, "s_warehouse": "Gudang - C"},
            {"item_code": "S", "qty": 1, "is_finished_item": 1, "t_warehouse": "Gudang - C"}]}))?;
    document::insert(&mut ctx, &mut repack)?;
    document::submit(&mut ctx, &mut repack)?;
    assert_eq!(balance(&mut ctx, "Varians - C")?, dec(30));
    assert_eq!(balance(&mut ctx, "Persediaan - C")?, dec(700));
    Ok(())
}

/// Transfer lewat gudang transit: penerimaan dibuat dari entri keluar dan mengisi `per_transferred`.
#[test]
fn transit_transfer_is_received_against_the_outward_entry() -> Result<()> {
    setup!(ctx);
    ctx.store.insert(
        "Warehouse",
        row(
            json!({"name": "Transit - C", "company": "_C", "is_group": 0, "account": "Persediaan - C",
            "warehouse_type": "Transit", "docstatus": 0}),
        )?,
    )?;
    submit(
        &mut ctx,
        "Material Receipt",
        json!({"item_code": "A", "qty": 10, "basic_rate": 100, "t_warehouse": "Gudang - C"}),
    )?;
    let send = |to: &str| -> Result<StockEntry> {
        let mut doc = entry(
            "Material Transfer",
            json!({"item_code": "A", "qty": 5, "s_warehouse": "Gudang - C", "t_warehouse": to}),
        )?;
        doc.add_to_transit = true;
        Ok(doc)
    };
    let error = document::insert(&mut ctx, &mut send("Cabang - C")?).expect_err("bukan transit");
    assert!(
        error.to_string().contains("must be a Transit warehouse"),
        "{error}"
    );
    let mut sent = send("Transit - C")?;
    document::insert(&mut ctx, &mut sent)?;
    document::submit(&mut ctx, &mut sent)?;

    let receive = |ctx: &mut Ctx<'_>, qty: i64| -> Result<StockEntry> {
        let mut draft = erp_stock::mappers::make_stock_in_entry(ctx, &sent.base.name)?;
        draft.insert("to_warehouse".into(), Value::from("Cabang - C"));
        let mut doc: StockEntry = serde_json::from_value(Value::Object(draft))?;
        doc.items[0].qty = dec(qty);
        doc.items[0].transfer_qty = dec(qty);
        doc.items[0].t_warehouse = Some("Cabang - C".into());
        Ok(doc)
    };
    // stok lain di transit, agar penerimaan berlebih ditolak karena qty kirim, bukan karena stok kurang
    submit(
        &mut ctx,
        "Material Receipt",
        json!({"item_code": "A", "qty": 10, "basic_rate": 100, "t_warehouse": "Transit - C"}),
    )?;
    let mut excess = receive(&mut ctx, 6)?;
    document::insert(&mut ctx, &mut excess)?;
    let error = document::submit(&mut ctx, &mut excess).expect_err("melebihi yang dikirim");
    assert!(error.to_string().contains("cannot be greater"), "{error}");

    let mut arrived = receive(&mut ctx, 3)?;
    document::insert(&mut ctx, &mut arrived)?;
    document::submit(&mut ctx, &mut arrived)?;
    assert_eq!(bin(&mut ctx, "Transit - C")?, (dec(12), dec(1200)));
    assert_eq!(bin(&mut ctx, "Cabang - C")?, (dec(3), dec(300)));
    let outward: StockEntry = document::get(&mut ctx, &sent.base.name)?;
    assert_eq!(
        (outward.items[0].transferred_qty, outward.per_transferred),
        (dec(3), dec(60))
    );
    document::cancel(&mut ctx, &mut arrived)?;
    let outward: StockEntry = document::get(&mut ctx, &sent.base.name)?;
    assert_eq!(outward.per_transferred, dec(0));
    Ok(())
}

#[test]
fn quick_stock_balance_and_delivery_settings() -> Result<()> {
    use erp_stock::DeliverySettings;
    use erp_stock::quick_stock_balance::{StockItemArgs, get_stock_item_details};
    use frappe_core::{single, store};

    setup!(ctx);
    let receipt = json!({"item_code": "A", "qty": 10, "basic_rate": 100, "t_warehouse": "Gudang - C"});
    submit(&mut ctx, "Material Receipt", receipt)?;
    let transfer =
        json!({"item_code": "A", "qty": 3, "s_warehouse": "Gudang - C", "t_warehouse": "Cabang - C"});
    submit(&mut ctx, "Material Transfer", transfer)?;
    ctx.store.insert(
        "Warehouse",
        row(
            json!({"name": "Semua - C", "company": "_C", "is_group": 1, "lft": 1, "rgt": 6, "docstatus": 0}),
        )?,
    )?;
    for (name, lft) in [("Gudang - C", 2), ("Cabang - C", 4)] {
        store::set_value(
            ctx.store,
            "Warehouse",
            name,
            &[("lft", Value::from(lft)), ("rgt", Value::from(lft + 1))],
        )?;
    }
    ctx.store.insert(
        "Item Barcode",
        row(
            json!({"name": "bc1", "parent": "A", "parenttype": "Item", "parentfield": "barcodes",
            "idx": 1, "barcode": "899001"}),
        )?,
    )?;
    let args = |warehouse: &str, date: &str, item: Option<&str>, barcode: Option<&str>| StockItemArgs {
        warehouse: warehouse.to_string(),
        date: date.to_string(),
        item: item.map(str::to_string),
        barcode: barcode.map(str::to_string),
    };

    let one = get_stock_item_details(&mut ctx, args("Gudang - C", "2026-12-22", Some("A"), None))?;
    assert_eq!((one.item.as_str(), one.qty, one.value), ("A", 7.0, 700.0));
    assert_eq!(one.barcodes, vec!["899001".to_string()]);
    let group = get_stock_item_details(&mut ctx, args("Semua - C", "2026-12-22", None, Some("899001")))?;
    assert_eq!((group.item.as_str(), group.qty, group.value), ("A", 10.0, 1000.0));
    let before = get_stock_item_details(&mut ctx, args("Gudang - C", "2026-12-21", Some("A"), None))?;
    assert_eq!((before.qty, before.value), (0.0, 0.0));
    let error = get_stock_item_details(&mut ctx, args("Gudang - C", "2026-12-22", None, Some("000")))
        .expect_err("barcode tidak dikenal");
    assert!(error.to_string().contains("Invalid Barcode"), "{error}");
    let error = get_stock_item_details(&mut ctx, args("Tidak Ada", "2026-12-22", Some("A"), None))
        .expect_err("gudang tidak ada");
    assert!(error.to_string().contains("Insufficient Permission"), "{error}");

    let mut delivery: DeliverySettings = single::get_doc(&mut ctx)?;
    delivery.dispatch_attachment = Some("Standar".into());
    let error = document::save(&mut ctx, &mut delivery).expect_err("bukan Print Format Delivery Note");
    assert!(
        error
            .to_string()
            .contains("must be a Print Format for Delivery Note"),
        "{error}"
    );
    let mut delivery: DeliverySettings = single::get_doc(&mut ctx)?;
    delivery.stop_delay = 5;
    document::save(&mut ctx, &mut delivery)?;
    Ok(())
}

#[test]
fn stock_projected_qty_report() -> Result<()> {
    use frappe_core::{report, store};

    setup!(ctx);
    let receipt = json!({"item_code": "A", "qty": 10, "basic_rate": 100, "t_warehouse": "Gudang - C"});
    submit(&mut ctx, "Material Receipt", receipt)?;
    let transfer =
        json!({"item_code": "A", "qty": 3, "s_warehouse": "Gudang - C", "t_warehouse": "Cabang - C"});
    submit(&mut ctx, "Material Transfer", transfer)?;
    for (name, lft) in [("Gudang - C", 2), ("Cabang - C", 4)] {
        store::set_value(
            ctx.store,
            "Warehouse",
            name,
            &[("lft", Value::from(lft)), ("rgt", Value::from(lft + 1))],
        )?;
    }
    ctx.store.insert(
        "Item Reorder",
        row(
            json!({"name": "ro1", "parent": "A", "parenttype": "Item", "parentfield": "reorder_levels",
            "idx": 1, "warehouse": "Gudang - C", "warehouse_reorder_level": 20, "warehouse_reorder_qty": 5}),
        )?,
    )?;
    ctx.store.insert(
        "UOM Conversion Detail",
        row(
            json!({"name": "uc1", "parent": "A", "parenttype": "Item", "parentfield": "uoms",
            "idx": 1, "uom": "Box", "conversion_factor": 5}),
        )?,
    )?;

    let out = report::run(&mut ctx, "Stock Projected Qty", &row(json!({"company": "_C"}))?)?;
    assert_eq!(out.result.len(), 3, "{:?}", out.result);
    let (cabang, gudang, total) = (&out.result[0], &out.result[1], &out.result[2]);
    assert_eq!(cabang["warehouse"], "Cabang - C");
    assert_eq!(number(cabang, "actual_qty"), dec(3));
    assert_eq!(number(cabang, "shortage_qty"), dec(0));
    assert_eq!(gudang["warehouse"], "Gudang - C");
    assert_eq!(
        (number(gudang, "projected_qty"), number(gudang, "re_order_level")),
        (dec(7), dec(20))
    );
    assert_eq!(number(gudang, "shortage_qty"), dec(13));
    assert_eq!(total["item_code"], "Total");
    assert_eq!(number(total, "actual_qty"), dec(10));

    let filters = row(json!({"warehouse": "Gudang - C", "include_uom": "Box"}))?;
    let out = report::run(&mut ctx, "Stock Projected Qty", &filters)?;
    assert_eq!(out.result.len(), 2);
    assert_eq!(number(&out.result[0], "actual_qty_box"), Decimal::new(14, 1));
    assert!(out.columns.iter().any(|c| c.label == "Actual Qty (per Box)"));

    let out = report::run(&mut ctx, "Stock Projected Qty", &row(json!({"brand": "Lain"}))?)?;
    assert!(out.result.is_empty());
    Ok(())
}

fn request(kind: &str, item: Value) -> Result<MaterialRequest> {
    Ok(serde_json::from_value(
        json!({"material_request_type": kind, "company": "_C", "naming_series": "MAT-MR-.YYYY.-",
        "transaction_date": "2026-12-22", "items": [item]}),
    )?)
}

/// (status, per_ordered) tersimpan dan (indented_qty, projected_qty) Bin.
fn request_state(
    ctx: &mut Ctx<'_>,
    name: &str,
    warehouse: &str,
) -> Result<(String, Decimal, Decimal, Decimal)> {
    let doc: MaterialRequest = document::get(ctx, name)?;
    let rows = ctx.store.find("Bin", &[("warehouse", Value::from(warehouse))])?;
    Ok((
        doc.status.unwrap_or_default(),
        doc.per_ordered.normalize(),
        number(&rows[0], "indented_qty"),
        number(&rows[0], "projected_qty"),
    ))
}

#[test]
fn material_request_lifecycle() -> Result<()> {
    setup!(ctx);
    submit(
        &mut ctx,
        "Material Receipt",
        json!({"item_code": "A", "qty": 20, "basic_rate": 10, "t_warehouse": "Gudang - C"}),
    )?;
    let wanted = json!({"item_code": "A", "qty": 10, "schedule_date": "2026-12-25",
        "warehouse": "Cabang - C", "from_warehouse": "Gudang - C"});
    let mut doc = request("Material Transfer", wanted.clone())?;
    document::insert(&mut ctx, &mut doc)?;
    assert_eq!(doc.base.name, "MAT-MR-2026-00001");
    assert_eq!(doc.status.as_deref(), Some("Draft"));
    assert_eq!(
        doc.title.as_deref(),
        Some("Material Transfer Request for Barang A")
    );
    assert_eq!(doc.items[0].stock_qty, dec(10));
    assert_eq!(doc.schedule_date, NaiveDate::from_ymd_opt(2026, 12, 25));
    document::submit(&mut ctx, &mut doc)?;
    let name = doc.base.name.clone();
    assert_eq!(
        request_state(&mut ctx, &name, "Cabang - C")?,
        ("Pending".into(), dec(0), dec(10), dec(10))
    );

    let line = |qty: i64| {
        json!({"item_code": "A", "qty": qty, "s_warehouse": "Gudang - C", "t_warehouse": "Cabang - C",
        "material_request": name, "material_request_item": doc.items[0].base.name})
    };
    submit(&mut ctx, "Material Transfer", line(4))?;
    assert_eq!(
        request_state(&mut ctx, &name, "Cabang - C")?,
        ("Partially Received".into(), dec(40), dec(6), dec(10))
    );

    let error = submit(&mut ctx, "Material Transfer", line(7)).expect_err("melebihi permintaan");
    assert!(
        error
            .to_string()
            .contains("cannot be greater than requested quantity"),
        "{error}"
    );

    let mut rest = submit(&mut ctx, "Material Transfer", line(6))?;
    assert_eq!(
        request_state(&mut ctx, &name, "Cabang - C")?,
        ("Transferred".into(), dec(100), dec(0), dec(10))
    );
    document::cancel(&mut ctx, &mut rest)?;
    assert_eq!(
        request_state(&mut ctx, &name, "Cabang - C")?,
        ("Partially Received".into(), dec(40), dec(6), dec(10))
    );

    MaterialRequest::update_status(&mut ctx, &name, "Stopped")?;
    assert_eq!(
        request_state(&mut ctx, &name, "Cabang - C")?,
        ("Stopped".into(), dec(40), dec(0), dec(4))
    );
    let error = submit(&mut ctx, "Material Transfer", line(1)).expect_err("sudah dihentikan");
    assert!(error.to_string().contains("cancelled or stopped"), "{error}");
    MaterialRequest::update_status(&mut ctx, &name, "Pending")?;
    assert_eq!(
        request_state(&mut ctx, &name, "Cabang - C")?,
        ("Partially Received".into(), dec(40), dec(6), dec(10))
    );

    // Material Issue mengurangi qty diminta; cancel mengembalikannya
    let mut issue = request(
        "Material Issue",
        json!({"item_code": "A", "qty": 5, "schedule_date": "2026-12-25", "warehouse": "Gudang - C"}),
    )?;
    document::insert(&mut ctx, &mut issue)?;
    document::submit(&mut ctx, &mut issue)?;
    let indented = |ctx: &mut Ctx<'_>| erp_stock::material_request::indented_qty(ctx, "A", "Gudang - C");
    assert_eq!(indented(&mut ctx)?, -5.0);
    document::cancel(&mut ctx, &mut issue)?;
    assert_eq!(indented(&mut ctx)?, 0.0);
    let cancelled: MaterialRequest = document::get(&mut ctx, &issue.base.name)?;
    assert_eq!(cancelled.status.as_deref(), Some("Cancelled"));

    // validasi
    for (item, message) in [
        (
            json!({"item_code": "A", "qty": 1, "warehouse": "Gudang - C"}),
            "Please enter the Required By",
        ),
        (
            json!({"item_code": "A", "qty": 1, "schedule_date": "2026-12-01", "warehouse": "Gudang - C"}),
            "cannot be before",
        ),
        (
            json!({"item_code": "A", "qty": 1, "schedule_date": "2026-12-25"}),
            "Warehouse is mandatory",
        ),
        (
            json!({"item_code": "A", "qty": 1, "schedule_date": "2026-12-25",
                "warehouse": "Gudang - C", "from_warehouse": "Gudang - C"}),
            "cannot be same",
        ),
    ] {
        let mut bad = request("Material Transfer", item)?;
        let error = document::insert(&mut ctx, &mut bad).expect_err(message);
        assert!(error.to_string().contains(message), "{error}");
    }
    let mut twice = request("Material Transfer", wanted.clone())?;
    twice.items.push(serde_json::from_value(wanted)?);
    let error = document::insert(&mut ctx, &mut twice).expect_err("baris ganda");
    assert!(error.to_string().contains("multiple times"), "{error}");
    Ok(())
}

#[test]
fn stock_balance_report() -> Result<()> {
    use frappe_core::{report, store};

    setup!(ctx);
    for (qty, rate, day) in [(10, 100, 1), (5, 130, 10)] {
        let line = json!({"item_code": "A", "qty": qty, "basic_rate": rate, "t_warehouse": "Gudang - C"});
        let mut doc = entry("Material Receipt", line)?;
        doc.set_posting_time = true;
        doc.posting_date = NaiveDate::from_ymd_opt(2026, 12, day);
        doc.posting_time = Some(Default::default());
        document::insert(&mut ctx, &mut doc)?;
        document::submit(&mut ctx, &mut doc)?;
    }
    submit(
        &mut ctx,
        "Material Transfer",
        json!({"item_code": "A", "qty": 4, "s_warehouse": "Gudang - C", "t_warehouse": "Cabang - C"}),
    )?;
    for (name, lft) in [("Gudang - C", 2), ("Cabang - C", 4)] {
        store::set_value(
            ctx.store,
            "Warehouse",
            name,
            &[("lft", Value::from(lft)), ("rgt", Value::from(lft + 1))],
        )?;
    }

    let filters = row(json!({"company": "_C", "from_date": "2026-12-05", "to_date": "2026-12-31"}))?;
    let out = report::run(&mut ctx, "Stock Balance", &filters)?;
    // baris Total di akhir
    assert_eq!(out.result.len(), 3, "{:?}", out.result);
    let find = |warehouse: &str| {
        out.result
            .iter()
            .find(|r| r.get("warehouse").and_then(Value::as_str) == Some(warehouse))
            .expect("baris gudang")
    };
    let gudang = find("Gudang - C");
    let values = |r: &Row| {
        [
            "opening_qty",
            "opening_val",
            "in_qty",
            "in_val",
            "out_qty",
            "out_val",
            "bal_qty",
            "bal_val",
        ]
        .map(|f| number(r, f))
    };
    assert_eq!(values(gudang), [10, 1000, 5, 650, 4, 400, 11, 1250].map(dec));
    assert_eq!(values(find("Cabang - C")), [0, 0, 4, 400, 0, 0, 4, 400].map(dec));

    let filters =
        row(json!({"from_date": "2026-12-05", "to_date": "2026-12-09", "warehouse": "Gudang - C"}))?;
    let out = report::run(&mut ctx, "Stock Balance", &filters)?;
    assert_eq!(out.result.len(), 2);
    assert_eq!(values(&out.result[0]), [10, 1000, 0, 0, 0, 0, 10, 1000].map(dec));

    let filters = row(json!({"from_date": "2026-12-05", "to_date": "2026-12-31", "item_code": ["Z"]}))?;
    assert!(
        report::run(&mut ctx, "Stock Balance", &filters)?
            .result
            .is_empty()
    );
    assert!(report::run(&mut ctx, "Stock Balance", &Row::new()).is_err());
    Ok(())
}

fn pick_list(purpose: &str, location: Value) -> Result<PickList> {
    Ok(serde_json::from_value(
        json!({"company": "_C", "purpose": purpose, "naming_series": "STO-PICK-.YYYY.-",
        "locations": [location]}),
    )?)
}

/// (gudang, stock_qty) tiap baris.
fn allocation(doc: &PickList) -> Vec<(String, Decimal)> {
    doc.locations
        .iter()
        .map(|r| (r.warehouse.clone().unwrap_or_default(), r.stock_qty.normalize()))
        .collect()
}

fn pick_status(ctx: &mut Ctx<'_>, name: &str) -> Result<String> {
    let doc: PickList = document::get(ctx, name)?;
    Ok(doc.status.unwrap_or_default())
}

#[test]
fn pick_list_allocation_and_transfer() -> Result<()> {
    setup!(ctx);
    for (qty, warehouse) in [(10, "Gudang - C"), (5, "Cabang - C")] {
        submit(
            &mut ctx,
            "Material Receipt",
            json!({"item_code": "A", "qty": qty, "basic_rate": 10, "t_warehouse": warehouse}),
        )?;
    }
    let mut first = pick_list("Material Transfer", json!({"item_code": "A", "qty": 12}))?;
    document::insert(&mut ctx, &mut first)?;
    assert_eq!(first.status.as_deref(), Some("Draft"));
    assert_eq!(
        allocation(&first),
        [("Gudang - C".into(), dec(10)), ("Cabang - C".into(), dec(2))]
    );
    document::submit(&mut ctx, &mut first)?;
    assert_eq!(first.locations[0].picked_qty, dec(10));
    let name = first.base.name.clone();
    assert_eq!(pick_status(&mut ctx, &name)?, "Open");

    // sisa stok yang tidak dipegang daftar lain hanya 3 di cabang
    let mut second = pick_list("Material Transfer", json!({"item_code": "A", "qty": 4}))?;
    document::insert(&mut ctx, &mut second)?;
    assert_eq!(allocation(&second), [("Cabang - C".into(), dec(3))]);

    let mut manual = pick_list(
        "Material Transfer",
        json!({"item_code": "A", "qty": 5, "picked_qty": 5, "warehouse": "Cabang - C"}),
    )?;
    manual.pick_manually = true;
    let error = document::insert(&mut ctx, &mut manual).expect_err("stok dipegang");
    assert!(
        error.to_string().contains("greater than available stock"),
        "{error}"
    );

    let transfer = |ctx: &mut Ctx<'_>, at: usize, qty: i64, from: &str, to: &str| -> Result<StockEntry> {
        let mut doc = entry(
            "Material Transfer",
            json!({"item_code": "A", "qty": qty, "s_warehouse": from, "t_warehouse": to,
                "pick_list_item": first.locations[at].base.name}),
        )?;
        doc.pick_list = Some(name.clone());
        document::insert(ctx, &mut doc)?;
        document::submit(ctx, &mut doc)?;
        Ok(doc)
    };
    transfer(&mut ctx, 0, 10, "Gudang - C", "Cabang - C")?;
    assert_eq!(pick_status(&mut ctx, &name)?, "Partially Transferred");
    let error = transfer(&mut ctx, 0, 1, "Gudang - C", "Cabang - C").expect_err("melebihi picked");
    assert!(error.to_string().contains("transferred more than"), "{error}");

    let mut rest = transfer(&mut ctx, 1, 2, "Cabang - C", "Gudang - C")?;
    assert_eq!(pick_status(&mut ctx, &name)?, "Completed");
    document::cancel(&mut ctx, &mut rest)?;
    assert_eq!(pick_status(&mut ctx, &name)?, "Partially Transferred");
    Ok(())
}

#[test]
fn pick_list_updates_sales_order() -> Result<()> {
    setup!(ctx);
    submit(
        &mut ctx,
        "Material Receipt",
        json!({"item_code": "A", "qty": 10, "basic_rate": 10, "t_warehouse": "Gudang - C"}),
    )?;
    ctx.store.insert(
        "Sales Order",
        row(json!({"name": "SO-1", "company": "_C", "status": "To Deliver and Bill", "docstatus": 1}))?,
    )?;
    ctx.store.insert(
        "Sales Order Item",
        row(
            json!({"name": "SOI-1", "parent": "SO-1", "parenttype": "Sales Order", "parentfield": "items",
            "idx": 1, "item_code": "A", "qty": 4, "stock_qty": 4, "uom": "Nos", "conversion_factor": 1,
            "docstatus": 1}),
        )?,
    )?;
    let line =
        |qty: i64| json!({"item_code": "A", "qty": qty, "sales_order": "SO-1", "sales_order_item": "SOI-1"});
    let picked = |ctx: &mut Ctx<'_>| -> Result<(Decimal, Decimal)> {
        let item = ctx
            .store
            .find("Sales Order Item", &[("name", Value::from("SOI-1"))])?;
        let order = ctx.store.find("Sales Order", &[("name", Value::from("SO-1"))])?;
        Ok((number(&item[0], "picked_qty"), number(&order[0], "per_picked")))
    };

    let mut doc = pick_list("Delivery", line(4))?;
    document::insert(&mut ctx, &mut doc)?;
    document::submit(&mut ctx, &mut doc)?;
    assert_eq!(picked(&mut ctx)?, (dec(4), dec(100)));
    assert_eq!(pick_status(&mut ctx, &doc.base.name)?, "Open");
    document::cancel(&mut ctx, &mut doc)?;
    assert_eq!(picked(&mut ctx)?, (dec(0), dec(0)));
    assert_eq!(pick_status(&mut ctx, &doc.base.name)?, "Cancelled");

    let mut over = pick_list("Delivery", line(5))?;
    document::insert(&mut ctx, &mut over)?;
    let error = document::submit(&mut ctx, &mut over).expect_err("melebihi pesanan");
    assert!(
        error.to_string().contains("more than required quantity"),
        "{error}"
    );
    assert_eq!(picked(&mut ctx)?, (dec(0), dec(0)));
    Ok(())
}
