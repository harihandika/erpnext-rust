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
    insert(&mut store, SLE, entry("S1", "2026-12-10", "12:00:00", 5, 5))?;
    // Entri tanggal 9 menjaga bacaan saldo awal, yang hanya mengambil entri sebelum `from_date`.
    for date in ["2026-12-09", "2026-12-10"] {
        for (name, field, value) in [
            ("LUAR-item", "item_code", json!("B")),
            ("LUAR-gudang", "warehouse", json!("Luar")),
            ("LUAR-perusahaan", "warehouse", json!("W3")),
            ("LUAR-status", "docstatus", json!(2)),
            ("LUAR-batal", "is_cancelled", json!(1)),
        ] {
            let mut row = entry(&format!("{name}-{date}"), date, "12:00:00", 5, 5);
            row[field] = value;
            if row["warehouse"] == "W3" {
                row["company"] = json!("D");
            }
            insert(&mut store, SLE, row)?;
        }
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

    // Saldo sebelum opname hanya membaca item dan gudang yang sama sampai waktu opname.
    let mut adjustment = entry("Opname", "2026-12-10", "13:00:00", 0, 9);
    adjustment["voucher_type"] = json!("Stock Reconciliation");
    for mut row in [
        entry("S2", "2026-12-10", "12:00:00", 5, 5),
        adjustment,
        entry("LUAR-sesudah", "2026-12-10", "14:00:00", 1, 10),
    ] {
        row["warehouse"] = json!("W2");
        insert(ctx.store, SLE, row)?;
    }
    let rows = run(&mut ctx, "Stock Ledger", json!({"voucher_no": "Opname"}))?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["in_qty"], 4);
    Ok(())
}

#[test]
fn tied_posting_and_creation_keep_find_order() -> Result<()> {
    let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    fixtures(&mut *store)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    // Di PostgreSQL urutan sisip kebalikan dari urutan find, supaya query tanpa `order by` ketahuan.
    let mut adjustment = entry("Opname", "2026-12-10", "12:00:00", 0, 9);
    adjustment["idx"] = json!(2);
    adjustment["voucher_type"] = json!("Stock Reconciliation");
    adjustment["stock_value_difference"] = json!(400);
    insert(ctx.store, SLE, adjustment)?;
    let mut receipt = entry("Masuk", "2026-12-10", "12:00:00", 5, 5);
    receipt["idx"] = json!(10);
    insert(ctx.store, SLE, receipt)?;

    // Saat kedua waktu sama, pengurutan stabil lama mempertahankan urutan find masing-masing Store.
    let expected = ctx.store.find(SLE, &[("is_cancelled", json!(0))])?;
    assert_eq!(expected.len(), 2);
    let balance = if expected[0]["name"] == "Masuk" { 9 } else { 14 };
    let rows = run(&mut ctx, "Stock Ledger", json!({"company": "C"}))?;
    assert_eq!(rows.len(), expected.len());
    for (row, source) in rows.iter().zip(&expected) {
        assert_eq!(row["stock_ledger_entry"], source["name"]);
    }
    let rows = run(&mut ctx, "Stock Balance", filters())?;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["bal_qty"], balance);
    assert_eq!(rows[0]["bal_val"], balance * 100);
    Ok(())
}

#[test]
fn stock_balance_limits_large_item_lists_in_postgres() -> Result<()> {
    let Ok(url) = std::env::var(TEST_PG_URL) else {
        return Ok(());
    };
    let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
    let reg = registry()?;
    let mut store = guarded_store(&url, &reg)?;
    let mut ctx = Ctx::new(&mut store, &reg, "Administrator");
    // A di akhir daftar unik juga mendeteksi daftar yang dipotong pada batas parameter PostgreSQL.
    let mut unique: Vec<Value> = (0..65_535).map(|i| Value::from(format!("X{i}"))).collect();
    unique.push(json!("A"));
    for codes in [vec![json!("A"); 30_001], unique] {
        let mut selection = filters();
        selection["item_code"] = Value::Array(codes);
        let rows = run(&mut ctx, "Stock Balance", selection)?;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["item_code"], "A");
        assert_eq!(rows[1]["item_code"], "Total");
        for row in rows {
            assert_eq!(row["bal_qty"], 5);
            assert_eq!(row["bal_val"], 500);
        }
    }
    Ok(())
}

#[test]
fn stock_ledger_limits_opening_and_movements_to_permitted_warehouses() -> Result<()> {
    use frappe_core::users;

    let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    fixtures(&mut *store)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    for (warehouse, qty) in [("W1", 5), ("W2", 20)] {
        for mut row in [
            entry(&format!("Awal-{warehouse}"), "2026-12-09", "12:00:00", qty, qty),
            entry(
                &format!("Masuk-{warehouse}"),
                "2026-12-10",
                "12:00:00",
                1,
                qty + 1,
            ),
        ] {
            row["warehouse"] = json!(warehouse);
            insert(ctx.store, SLE, row)?;
        }
    }
    let user = "gudang@example.com";
    users::add_role(&mut ctx, "Stock User", true)?;
    users::add_user(&mut ctx, user, "Gudang", &["Stock User"])?;
    users::add_user_permission(&mut ctx, "Warehouse", "W1", user, None, false)?;
    ctx.user = user.into();
    let rows = run(&mut ctx, "Stock Ledger", filters())?;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["item_code"], "'Opening'");
    assert_eq!(rows[0]["qty_after_transaction"], 5);
    assert_eq!(rows[0]["stock_value"], 500);
    assert_eq!(rows[1]["warehouse"], "W1");
    assert_eq!(rows[1]["stock_ledger_entry"], "Masuk-W1");
    let mut selection = filters();
    selection["warehouse"] = json!("W2");
    assert!(run(&mut ctx, "Stock Ledger", selection)?.is_empty());
    Ok(())
}

#[test]
fn missing_idx_precedes_positive_idx_at_the_same_time() -> Result<()> {
    let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    fixtures(&mut *store)?;
    let mut adjustment = entry("A", "2026-12-10", "12:00:00", 0, 9);
    adjustment["idx"] = json!(1);
    adjustment["voucher_type"] = json!("Stock Reconciliation");
    adjustment["stock_value_difference"] = json!(400);
    insert(&mut *store, SLE, adjustment)?;
    // `find` di memori menganggap idx yang tidak diisi bernilai nol, seperti default kolom PostgreSQL.
    insert(&mut *store, SLE, entry("Z", "2026-12-10", "12:00:00", 5, 5))?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    let rows = run(&mut ctx, "Stock Balance", filters())?;
    assert_eq!(rows[0]["bal_qty"], 9);
    assert_eq!(rows[0]["bal_val"], 900);
    let rows = run(&mut ctx, "Stock Ledger", filters())?;
    assert_eq!(rows[1]["stock_ledger_entry"], "Z");
    assert_eq!(rows[2]["stock_ledger_entry"], "A");
    assert_eq!(rows[2]["in_qty"], 4);
    Ok(())
}

#[test]
fn missing_posting_date_is_left_out_like_python() -> Result<()> {
    let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    fixtures(&mut *store)?;
    let mut row = entry("TanpaTanggal", "2026-12-09", "12:00:00", 3, 3);
    row["posting_date"] = Value::Null;
    row["posting_datetime"] = Value::Null;
    insert(&mut *store, SLE, row)?;
    let mut adjustment = entry("Opname", "2026-12-10", "12:00:00", 0, 9);
    adjustment["voucher_type"] = json!("Stock Reconciliation");
    adjustment["stock_value_difference"] = json!(900);
    insert(&mut *store, SLE, adjustment)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");

    // Di SQL Python, perbandingan tanggal dengan NULL tidak pernah benar.
    let rows = run(&mut ctx, "Stock Balance", filters())?;
    assert_eq!(rows[0]["opening_qty"], 0);
    assert_eq!(rows[0]["in_qty"], 9);
    assert_eq!(rows[0]["bal_qty"], 9);
    let rows = run(&mut ctx, "Stock Ledger", filters())?;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["item_code"], "'Opening'");
    assert_eq!(rows[0]["qty_after_transaction"], 0);
    assert_eq!(rows[1]["stock_ledger_entry"], "Opname");
    assert_eq!(rows[1]["in_qty"], 9);
    Ok(())
}

#[test]
fn dates_are_read_like_python_getdate() -> Result<()> {
    let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    fixtures(&mut *store)?;
    for row in [
        entry("Awal", "2026-11-30", "12:00:00", 2, 2),
        entry("Masuk", "2026-12-05", "12:00:00", 10, 12),
        entry("Akhir", "2026-12-31", "18:00:00", 1, 13),
    ] {
        insert(&mut *store, SLE, row)?;
    }
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    let period = |from: &str, to: &str| {
        let mut selection = filters();
        selection["from_date"] = json!(from);
        selection["to_date"] = json!(to);
        selection
    };
    for (from, to) in [
        ("2026-12-01", "2026-12-31"),
        ("2026-12-1", "2026-12-31 00:00:00"),
        ("2026-12-01 08:30:00.5", "2026-12-31T00:00:00"),
    ] {
        for report in ["Stock Balance", "Serial and Batch Wise Stock Balance"] {
            let rows = run(&mut ctx, report, period(from, to))?;
            assert_eq!(rows[0]["opening_qty"], 2, "{report} {from} {to}");
            assert_eq!(rows[0]["in_qty"], 11, "{report} {from} {to}");
            assert_eq!(rows[0]["bal_qty"], 13, "{report} {from} {to}");
        }
        let rows = run(&mut ctx, "Stock Ledger", period(from, to))?;
        assert_eq!(rows.len(), 3, "{from} {to}");
        assert_eq!(rows[0]["qty_after_transaction"], 2, "{from} {to}");
        assert_eq!(rows[2]["stock_ledger_entry"], "Akhir");
    }

    // Dibandingkan sebagai tanggal, bukan teks: "2026-12-9" sebelum "2026-12-10".
    assert!(run(&mut ctx, "Stock Balance", period("2026-12-9", "2026-12-10")).is_ok());
    for report in [
        "Stock Balance",
        "Stock Ledger",
        "Serial and Batch Wise Stock Balance",
        "Available Serial No",
    ] {
        for bad in ["2026-02-29", "26-12-1", "2026-12-01 25:00:00", "bukan tanggal"] {
            for selection in [period(bad, "2026-12-31"), period("2026-01-01", bad)] {
                assert!(
                    matches!(run(&mut ctx, report, selection), Err(Error::Validation { .. })),
                    "{report} {bad}"
                );
            }
        }
    }
    Ok(())
}
