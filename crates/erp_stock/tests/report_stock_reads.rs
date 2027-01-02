//! Batas bacaan Stock Balance dan Stock Ledger serta saldo di kedua sisi batas tanggal.

use std::sync::{Mutex, PoisonError};

use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::query::StoreQuery;
use frappe_core::store::{Filters, SessionRow};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Error, Registry, Result, Row, Store, builtin, report, test_store};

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
        "stock_value_difference": qty * 100, "stock_value": balance * 100, "stock_queue": "[]"})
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

/// Mencatat baris yang dikirim store ke laporan. Penyaringan di dalam store tidak ikut tercatat.
struct Recorder {
    inner: Box<dyn Store>,
    reads: Vec<(String, Vec<Row>)>,
}

impl Recorder {
    fn new(reg: &Registry) -> Result<Recorder> {
        let mut inner = test_store(reg)?;
        fixtures(&mut *inner)?;
        Ok(Recorder {
            inner,
            reads: Vec::new(),
        })
    }

    /// Jalankan laporan sebagai Administrator dan kembalikan hasilnya beserta bacaan selama laporan itu.
    fn run(&mut self, reg: &Registry, name: &str, filters: Value) -> Result<(Vec<Row>, Reads)> {
        self.reads.clear();
        let rows = run(&mut Ctx::new(self, reg, "Administrator"), name, filters)?;
        Ok((rows, Reads(std::mem::take(&mut self.reads))))
    }

    fn record(&mut self, doctype: &str, rows: Vec<Row>) -> Vec<Row> {
        self.reads.push((doctype.to_string(), rows.clone()));
        rows
    }
}

struct Reads(Vec<(String, Vec<Row>)>);

impl Reads {
    fn of(&self, doctype: &str) -> Vec<&Vec<Row>> {
        self.0
            .iter()
            .filter(|(d, _)| d == doctype)
            .map(|(_, rows)| rows)
            .collect()
    }

    /// Nama semua baris `doctype` yang dibaca, urut dan tanpa duplikat.
    fn names(&self, doctype: &str) -> Vec<&str> {
        let mut names: Vec<&str> = self
            .of(doctype)
            .into_iter()
            .flatten()
            .filter_map(|r| r["name"].as_str())
            .collect();
        names.sort_unstable();
        names.dedup();
        names
    }
}

impl Store for Recorder {
    fn find(&mut self, doctype: &str, filters: Filters<'_>) -> Result<Vec<Row>> {
        let rows = self.inner.find(doctype, filters)?;
        Ok(self.record(doctype, rows))
    }
    fn query(&mut self, doctype: &str, query: &StoreQuery) -> Result<Vec<Row>> {
        let rows = self.inner.query(doctype, query)?;
        Ok(self.record(doctype, rows))
    }
    fn begin(&mut self) -> Result<()> {
        self.inner.begin()
    }
    fn commit(&mut self) -> Result<()> {
        self.inner.commit()
    }
    fn rollback(&mut self) -> Result<()> {
        self.inner.rollback()
    }
    fn insert(&mut self, doctype: &str, row: Row) -> Result<()> {
        self.inner.insert(doctype, row)
    }
    fn update(&mut self, doctype: &str, row: Row) -> Result<()> {
        self.inner.update(doctype, row)
    }
    fn delete(&mut self, doctype: &str, filters: Filters<'_>) -> Result<usize> {
        self.inner.delete(doctype, filters)
    }
    fn next_series(&mut self, key: &str) -> Result<u64> {
        self.inner.next_series(key)
    }
    fn singles(&mut self, doctype: &str) -> Result<Row> {
        self.inner.singles(doctype)
    }
    fn set_singles(&mut self, doctype: &str, values: &Row, replace: bool) -> Result<()> {
        self.inner.set_singles(doctype, values, replace)
    }
    fn password_hash(&mut self, doctype: &str, name: &str, field: &str) -> Result<Option<String>> {
        self.inner.password_hash(doctype, name, field)
    }
    fn set_password_hash(&mut self, doctype: &str, name: &str, field: &str, value: &str) -> Result<()> {
        self.inner.set_password_hash(doctype, name, field, value)
    }
    fn session_insert(&mut self, row: SessionRow) -> Result<()> {
        self.inner.session_insert(row)
    }
    fn session_get(&mut self, sid: &str) -> Result<Option<SessionRow>> {
        self.inner.session_get(sid)
    }
    fn session_update(&mut self, sid: &str, data: &str, lastupdate: &str) -> Result<()> {
        self.inner.session_update(sid, data, lastupdate)
    }
    fn session_delete(&mut self, sid: &str) -> Result<()> {
        self.inner.session_delete(sid)
    }
    fn session_list(&mut self, user: &str) -> Result<Vec<(String, String)>> {
        self.inner.session_list(user)
    }
    fn encrypted_password(&mut self, doctype: &str, name: &str, field: &str) -> Result<Option<String>> {
        self.inner.encrypted_password(doctype, name, field)
    }
    fn set_encrypted_password(&mut self, doctype: &str, name: &str, field: &str, value: &str) -> Result<()> {
        self.inner.set_encrypted_password(doctype, name, field, value)
    }
}

/// Satu entri relevan (`S1`) dan entri `LUAR-*` yang tidak boleh terbaca.
fn guarded_store(reg: &Registry) -> Result<Recorder> {
    let mut store = Recorder::new(reg)?;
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
    Ok(store)
}

#[test]
fn stock_balance_reads_only_matching_entries() -> Result<()> {
    let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
    let reg = registry()?;
    let mut store = guarded_store(&reg)?;
    let mut row = entry("LUAR-tipe", "2026-12-10", "12:00:00", 1, 1);
    row["warehouse"] = json!("W2");
    insert(&mut store, SLE, row)?;
    let mut selection = filters();
    selection["warehouse_type"] = json!("Stores");
    let (rows, reads) = store.run(&reg, "Stock Balance", selection)?;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["bal_qty"], 5);
    assert_eq!(reads.names(SLE), ["S1"]);
    Ok(())
}

#[test]
fn stock_ledger_reads_only_matching_entries() -> Result<()> {
    let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
    let reg = registry()?;
    let mut store = guarded_store(&reg)?;
    let (rows, reads) = store.run(&reg, "Stock Ledger", filters())?;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["item_code"], "'Opening'");
    assert_eq!(rows[1]["stock_ledger_entry"], "S1");
    assert_eq!(reads.names(SLE), ["S1"]);

    // Tanpa gudang tidak ada bacaan saldo awal: batas bawah berlaku bagi semua baris yang dimuat.
    let mut before = entry("LUAR-sebelum", "2026-12-09", "23:59:59.999999", 1, 1);
    before["project"] = json!("R");
    insert(&mut store, SLE, before)?;
    let selection = json!({"from_date": "2026-12-10", "project": "R"});
    let (rows, reads) = store.run(&reg, "Stock Ledger", selection)?;
    assert!(rows.is_empty());
    assert!(reads.names(SLE).is_empty());

    let mut project = entry("LUAR-proyek", "2026-12-10", "12:00:00", 1, 1);
    project["voucher_no"] = json!("S1");
    project["project"] = json!("Q");
    insert(&mut store, SLE, project)?;
    insert(
        &mut store,
        SLE,
        entry("LUAR-voucher", "2026-12-10", "12:00:00", 1, 1),
    )?;
    let selection = json!({"from_date": "2026-12-10", "to_date": "2026-12-11",
        "voucher_no": "S1", "project": "P"});
    let (rows, reads) = store.run(&reg, "Stock Ledger", selection)?;
    assert_eq!(rows.len(), 1);
    assert_eq!(reads.names(SLE), ["S1"]);

    // Saldo sebelum opname hanya membaca item dan gudang yang sama sampai waktu opname.
    let mut adjustment = entry("Opname", "2026-12-10", "13:00:00", 0, 9);
    adjustment["voucher_type"] = json!("Stock Reconciliation");
    for mut row in [
        entry("S2", "2026-12-10", "12:00:00", 5, 5),
        adjustment,
        entry("LUAR-sesudah", "2026-12-10", "14:00:00", 1, 10),
    ] {
        row["warehouse"] = json!("W2");
        insert(&mut store, SLE, row)?;
    }
    let (rows, reads) = store.run(&reg, "Stock Ledger", json!({"voucher_no": "Opname"}))?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["in_qty"], 4);
    assert_eq!(reads.names(SLE), ["Opname", "S2"]);
    Ok(())
}

#[test]
fn opening_vouchers_are_read_together() -> Result<()> {
    let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
    let reg = registry()?;
    let mut store = Recorder::new(&reg)?;
    for (name, docstatus, is_opening, date, hour, qty, balance) in [
        ("Pembukaan", 1, "Yes", "2026-12-10", "01:00:00", 10, 10),
        ("Biasa-1", 1, "No", "2026-12-10", "02:00:00", 1, 11),
        ("Biasa-2", 1, "No", "2026-12-10", "03:00:00", 1, 12),
        ("Draf", 0, "Yes", "2026-12-10", "04:00:00", 1, 13),
        ("Nanti", 1, "Yes", "2026-12-12", "05:00:00", 1, 14),
    ] {
        insert(
            &mut store,
            "Stock Entry",
            json!({"name": name, "docstatus": docstatus, "is_opening": is_opening, "posting_date": date}),
        )?;
        insert(&mut store, SLE, entry(name, "2026-12-10", hour, qty, balance))?;
    }
    for (name, purpose, hour, balance) in [
        ("Opname-awal", "Opening Stock", "06:00:00", 20),
        ("Opname", "Stock Reconciliation", "07:00:00", 23),
    ] {
        insert(
            &mut store,
            "Stock Reconciliation",
            json!({"name": name, "docstatus": 1, "purpose": purpose, "posting_date": "2026-12-10"}),
        )?;
        let mut row = entry(name, "2026-12-10", hour, 0, balance);
        row["voucher_type"] = json!("Stock Reconciliation");
        insert(&mut store, SLE, row)?;
    }

    for report in ["Stock Balance", "Serial and Batch Wise Stock Balance"] {
        let (rows, reads) = store.run(&reg, report, filters())?;
        assert_eq!(rows[0]["opening_qty"], 16, "{report}"); // 10, lalu opname awal dari 14 ke 20
        assert_eq!(rows[0]["in_qty"], 7, "{report}");
        assert_eq!(rows[0]["bal_qty"], 23, "{report}");
        // Jumlah query tidak tumbuh bersama jumlah voucher.
        let passes = if report == "Stock Balance" { 1 } else { 2 };
        assert_eq!(reads.of("Stock Entry").len(), passes, "{report}");
        assert_eq!(reads.names("Stock Entry"), ["Pembukaan"]);
        assert_eq!(reads.of("Stock Reconciliation").len(), passes, "{report}");
        assert_eq!(reads.names("Stock Reconciliation"), ["Opname-awal"]);
    }
    Ok(())
}

#[test]
fn stock_ledger_opening_reads_only_the_last_entry_of_each_pair() -> Result<()> {
    let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
    let reg = registry()?;
    let mut store = Recorder::new(&reg)?;
    for (warehouse, balances) in [("W1", [3, 4, 5]), ("W2", [7, 8, 9])] {
        for (day, balance) in (7..).zip(balances) {
            let mut row = entry(
                &format!("{warehouse}-{day}"),
                &format!("2026-12-0{day}"),
                "12:00:00",
                1,
                balance,
            );
            row["warehouse"] = json!(warehouse);
            insert(&mut store, SLE, row)?;
        }
    }
    // Waktu posting sama: `creation` lalu `name` yang menentukan entri terakhir.
    let mut later = entry("W1-9-akhir", "2026-12-09", "12:00:00", 1, 6);
    later["creation"] = json!("2026-12-09 12:00:01");
    insert(&mut store, SLE, later)?;
    let (rows, reads) = store.run(&reg, "Stock Ledger", filters())?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["qty_after_transaction"], 15);
    assert_eq!(rows[0]["stock_value"], 1500);
    assert_eq!(reads.names(SLE), ["W1-9-akhir", "W2-9"]);

    // Opname `Opening Stock` pada tanggal awal ikut saldo awal; entri lain pada tanggal itu tidak.
    insert(
        &mut store,
        "Stock Reconciliation",
        json!({"name": "Opname", "docstatus": 1, "purpose": "Opening Stock", "posting_date": "2026-12-10"}),
    )?;
    let mut adjustment = entry("Opname", "2026-12-10", "01:00:00", 0, 20);
    adjustment["voucher_type"] = json!("Stock Reconciliation");
    insert(&mut store, SLE, adjustment)?;
    insert(&mut store, SLE, entry("Masuk", "2026-12-10", "02:00:00", 5, 25))?;
    let (rows, _) = store.run(&reg, "Stock Ledger", filters())?;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["qty_after_transaction"], 29);
    assert_eq!(rows[1]["stock_ledger_entry"], "Masuk");
    Ok(())
}

#[test]
fn reports_skip_unused_columns() -> Result<()> {
    let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
    let reg = registry()?;
    let mut store = Recorder::new(&reg)?;
    insert(&mut store, SLE, entry("Awal", "2026-12-09", "12:00:00", 5, 5))?;
    insert(&mut store, SLE, entry("Masuk", "2026-12-10", "12:00:00", 5, 10))?;
    for report in ["Stock Balance", "Stock Ledger"] {
        let (_, reads) = store.run(&reg, report, filters())?;
        let rows: Vec<&Row> = reads.of(SLE).into_iter().flatten().collect();
        assert!(!rows.is_empty());
        assert!(rows.iter().all(|r| !r.contains_key("stock_queue")), "{report}");
    }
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
fn stock_balance_limits_large_item_lists() -> Result<()> {
    let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
    let reg = registry()?;
    let mut store = guarded_store(&reg)?;
    // A di akhir daftar unik juga mendeteksi daftar yang dipotong pada batas parameter PostgreSQL.
    let mut unique: Vec<Value> = (0..65_535).map(|i| Value::from(format!("X{i}"))).collect();
    unique.push(json!("A"));
    for codes in [vec![json!("A"); 30_001], unique] {
        let mut selection = filters();
        selection["item_code"] = Value::Array(codes);
        let (rows, reads) = store.run(&reg, "Stock Balance", selection)?;
        assert_eq!(reads.names(SLE), ["S1"]);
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
