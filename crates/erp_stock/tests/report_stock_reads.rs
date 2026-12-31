//! Batas bacaan Stock Balance dan Stock Ledger serta saldo di kedua sisi batas tanggal.

use std::sync::{Mutex, PoisonError};

use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::store::TEST_PG_URL;
use frappe_core::{
    CORE_DOCTYPE_JSON, Ctx, Error, PgStore, Registry, Result, Row, Store, builtin, report, test_store,
};

// Skema besar yang dibuat bersamaan bisa menghabiskan lock PostgreSQL.
static SCHEMA: Mutex<()> = Mutex::new(());
const SLE: &str = "Stock Ledger Entry";

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    erp_stock::register(&mut reg)?;
    Ok(reg)
}

fn insert(store: &mut dyn Store, doctype: &str, value: Value) -> Result<()> {
    store.insert(doctype, serde_json::from_value(value)?)
}

fn fixtures(store: &mut dyn Store) -> Result<()> {
    for name in ["C", "D"] {
        insert(
            store,
            "Company",
            json!({"name": name, "default_currency": "IDR", "docstatus": 0}),
        )?;
    }
    for name in ["A", "B"] {
        insert(
            store,
            "Item",
            json!({"name": name, "item_code": name, "stock_uom": "Nos", "docstatus": 0}),
        )?;
    }
    for (name, lft, rgt, company, kind) in [
        ("Induk", 1, 8, "", ""),
        ("W1", 2, 3, "C", "Stores"),
        ("W2", 4, 5, "C", "Transit"),
        ("W3", 6, 7, "D", "Stores"),
        ("Luar", 9, 10, "C", "Stores"),
    ] {
        insert(
            store,
            "Warehouse",
            json!({"name": name, "company": company, "warehouse_type": kind,
            "is_group": i32::from(name == "Induk"), "lft": lft, "rgt": rgt, "docstatus": 0}),
        )?;
    }
    Ok(())
}

fn entry(name: &str, date: &str, time: &str, qty: i32, balance: i32) -> Value {
    let at = format!("{date} {time}");
    json!({"name": name, "company": "C", "item_code": "A", "warehouse": "W1", "project": "P",
        "posting_date": date, "posting_time": time, "posting_datetime": at, "creation": at,
        "voucher_type": "Stock Entry", "voucher_no": name, "docstatus": 1, "is_cancelled": 0,
        "actual_qty": qty, "qty_after_transaction": balance, "valuation_rate": 100,
        "stock_value_difference": qty * 100, "stock_value": balance * 100})
}

fn filters() -> Value {
    json!({"from_date": "2026-12-10", "to_date": "2026-12-11", "company": "C",
        "item_code": ["A"], "warehouse": "Induk"})
}

fn run(ctx: &mut Ctx<'_>, name: &str, filters: Value) -> Result<Vec<Row>> {
    Ok(report::run(ctx, name, &serde_json::from_value(filters)?)?.result)
}

#[test]
fn opening_and_inclusive_dates() -> Result<()> {
    let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    fixtures(&mut *store)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    for row in [
        entry("Awal", "2026-12-09", "23:59:59.999999", 10, 10),
        entry("Masuk", "2026-12-10", "00:00:00.000000", 5, 15),
        entry("Keluar", "2026-12-11", "23:59:59.999999", -4, 11),
        entry("Besok", "2026-12-12", "00:00:00.000000", 99, 110),
    ] {
        insert(ctx.store, SLE, row)?;
    }
    let mut other = entry("Kedua", "2026-12-09", "08:00:00.000000", 3, 3);
    other["item_code"] = json!("B");
    other["warehouse"] = json!("W2");
    insert(ctx.store, SLE, other)?;

    let rows = run(&mut ctx, "Stock Balance", filters())?;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["warehouse"], "W1");
    assert_eq!(rows[1]["item_code"], "Total");
    for row in &rows {
        let fields = [
            "opening_qty",
            "opening_val",
            "in_qty",
            "in_val",
            "out_qty",
            "out_val",
            "bal_qty",
            "bal_val",
        ];
        assert_eq!(
            fields.map(|k| frappe_core::num::flt(&row[k])),
            [10, 1000, 5, 500, 4, 400, 11, 1100].map(Decimal::from)
        );
    }
    let mut selection = filters();
    selection["item_code"] = json!(["A", "B"]);
    let rows = run(&mut ctx, "Stock Ledger", selection.clone())?;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["item_code"], "'Opening'");
    assert_eq!(rows[0]["qty_after_transaction"], 13);
    assert_eq!(rows[0]["stock_value"], 1300);
    assert_eq!(rows[1]["stock_ledger_entry"], "Masuk");
    assert_eq!(rows[2]["stock_ledger_entry"], "Keluar");
    assert_eq!(rows[2]["out_qty"], -4);
    selection["warehouse_type"] = json!("Tidak Ada");
    assert!(run(&mut ctx, "Stock Balance", selection)?.is_empty());

    // Voucher tunggal: saldo sebelumnya berasal dari transaksi lain pada waktu posting yang sama.
    let mut adjustment = entry("Opname", "2026-12-10", "00:00:00.000000", 0, 9);
    adjustment["creation"] = json!("2026-12-10 00:00:00.000001");
    adjustment["voucher_type"] = json!("Stock Reconciliation");
    adjustment["stock_value_difference"] = json!(-600);
    insert(ctx.store, SLE, adjustment)?;
    let rows = run(&mut ctx, "Stock Ledger", json!({"voucher_no": "Opname"}))?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["out_qty"], -6);
    Ok(())
}

fn guarded_store(url: &str, reg: &Registry) -> Result<PgStore> {
    let mut store = PgStore::temp_schema(url, reg)?;
    fixtures(&mut store)?;
    let target = entry("S1", "2026-12-10", "12:00:00", 5, 5);
    insert(&mut store, SLE, target.clone())?;
    for (name, field, value) in [
        ("LUAR-item", "item_code", json!("B")),
        ("LUAR-gudang", "warehouse", json!("Luar")),
        ("LUAR-perusahaan", "warehouse", json!("W3")),
        ("LUAR-status", "docstatus", json!(2)),
        ("LUAR-batal", "is_cancelled", json!(1)),
    ] {
        let mut row = target.clone();
        row["name"] = json!(name);
        row["voucher_no"] = json!(name);
        row[field] = value;
        if row["warehouse"] == "W3" {
            row["company"] = json!("D");
        }
        insert(&mut store, SLE, row)?;
    }
    insert(
        &mut store,
        SLE,
        entry("LUAR-besok", "2026-12-12", "00:00:00", 1, 6),
    )?;
    // PgStore memproyeksikan semua kolom. Konversi ini gagal bila SQL mengembalikan baris di luar filter.
    store.execute(
        r#"alter table "tabStock Ledger Entry" rename to sle_fixture;
        create view "tabStock Ledger Entry" as
        select s.*, case when s.name like 'LUAR-%' then s.name::integer else 0 end as read_guard
        from sle_fixture s"#,
    )?;
    let error = store
        .find(SLE, &[("is_cancelled", json!(0))])
        .expect_err("bacaan luas harus gagal");
    assert!(
        matches!(error, Error::Database(ref message) if message.contains("LUAR-")),
        "{error}"
    );
    Ok(store)
}

#[test]
fn stock_balance_filters_in_postgres() -> Result<()> {
    let Ok(url) = std::env::var(TEST_PG_URL) else {
        return Ok(());
    };
    let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
    let reg = registry()?;
    let mut store = guarded_store(&url, &reg)?;
    let mut row = entry("LUAR-tipe", "2026-12-10", "12:00:00", 1, 1);
    row["warehouse"] = json!("W2");
    insert(&mut store, SLE, row)?;
    let mut ctx = Ctx::new(&mut store, &reg, "Administrator");
    let mut selection = filters();
    selection["warehouse_type"] = json!("Stores");
    let rows = run(&mut ctx, "Stock Balance", selection)?;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["bal_qty"], 5);
    Ok(())
}

#[test]
fn stock_ledger_filters_in_postgres() -> Result<()> {
    let Ok(url) = std::env::var(TEST_PG_URL) else {
        return Ok(());
    };
    let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
    let reg = registry()?;
    let mut store = guarded_store(&url, &reg)?;
    let mut ctx = Ctx::new(&mut store, &reg, "Administrator");
    let rows = run(&mut ctx, "Stock Ledger", filters())?;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["item_code"], "'Opening'");
    assert_eq!(rows[1]["stock_ledger_entry"], "S1");

    // Tanpa gudang tidak ada bacaan saldo awal: batas bawah berlaku bagi semua baris yang dimuat.
    let mut before = entry("LUAR-sebelum", "2026-12-09", "23:59:59.999999", 1, 1);
    before["project"] = json!("R");
    insert(ctx.store, SLE, before)?;
    let rows = run(
        &mut ctx,
        "Stock Ledger",
        json!({"from_date": "2026-12-10", "project": "R"}),
    )?;
    assert!(rows.is_empty());

    let mut project = entry("LUAR-proyek", "2026-12-10", "12:00:00", 1, 1);
    project["voucher_no"] = json!("S1");
    project["project"] = json!("Q");
    insert(ctx.store, SLE, project)?;
    insert(
        ctx.store,
        SLE,
        entry("LUAR-voucher", "2026-12-10", "12:00:00", 1, 1),
    )?;
    let rows = run(
        &mut ctx,
        "Stock Ledger",
        json!({"from_date": "2026-12-10", "to_date": "2026-12-11",
        "voucher_no": "S1", "project": "P"}),
    )?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["stock_ledger_entry"], "S1");
    Ok(())
}
