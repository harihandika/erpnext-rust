//! Serial and Batch Bundle pada Stock Entry: batch baru dan pemilihan FIFO, nilai per batch, nomor seri dari
//! series item, nilai per nomor seri, status Serial No, dan pembatalan.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};

use erp_stock::{PickList, StockEntry};
use frappe_core::meta::chrono::{Duration, NaiveDate, NaiveDateTime};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{
    CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, document, report, single, test_store,
};

/// Tes dijalankan bergantian: skema PostgreSQL yang dibuat paralel menghabiskan lock server.
static SCHEMA: Mutex<()> = Mutex::new(());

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
    for name in ["Gudang - C", "Cabang - C"] {
        ctx.store.insert(
            "Warehouse",
            row(
                json!({"name": name, "company": "_C", "is_group": 0, "account": "Persediaan - C",
                "docstatus": 0}),
            )?,
        )?;
    }
    for (name, batch, serial) in [("B", 1, 0), ("S", 0, 1)] {
        ctx.store.insert(
            "Item",
            row(
                json!({"name": name, "item_code": name, "item_name": name, "is_stock_item": 1,
                "stock_uom": "Nos", "valuation_method": "FIFO", "has_batch_no": batch,
                "create_new_batch": batch, "has_serial_no": serial, "serial_no_series": "SN-.####",
                "use_serial_no_wise_valuation": 1, "docstatus": 0}),
            )?,
        )?;
    }
    single::set_value(
        ctx,
        "Stock Settings",
        &[("enable_serial_and_batch_no_for_item", Value::from(1))],
    )?;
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

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn dec(v: i64) -> Decimal {
    Decimal::from(v)
}

fn bin(ctx: &mut Ctx<'_>, item: &str, warehouse: &str) -> Result<(Decimal, Decimal)> {
    let filters = [
        ("item_code", Value::from(item)),
        ("warehouse", Value::from(warehouse)),
    ];
    let rows = ctx.store.find("Bin", &filters)?;
    Ok((number(&rows[0], "actual_qty"), number(&rows[0], "stock_value")))
}

/// Qty batch (`batch_qty`) terurut dari batch yang dibuat lebih dulu.
fn batch_quantities(ctx: &mut Ctx<'_>) -> Result<Vec<Decimal>> {
    let mut rows = ctx.store.find("Batch", &[])?;
    rows.sort_by_key(|r| text(r, "creation").to_string());
    Ok(rows.iter().map(|r| number(r, "batch_qty")).collect())
}

fn serial(ctx: &mut Ctx<'_>, serial_no: &str) -> Result<Row> {
    let rows = ctx
        .store
        .find("Serial No", &[("serial_no", Value::from(serial_no))])?;
    Ok(rows.into_iter().next().expect("serial"))
}

#[test]
fn batches_are_created_picked_fifo_and_valued_per_batch() -> Result<()> {
    setup!(ctx);
    let receipt = |qty: i64, rate: i64| json!({"item_code": "B", "qty": qty, "basic_rate": rate, "t_warehouse": "Gudang - C"});
    submit(&mut ctx, "Material Receipt", receipt(10, 100))?;
    submit(&mut ctx, "Material Receipt", receipt(10, 200))?;
    assert_eq!(batch_quantities(&mut ctx)?, [dec(10), dec(10)]);

    // batch pertama habis, sisanya dari batch kedua
    let mut issue = submit(
        &mut ctx,
        "Material Issue",
        json!({"item_code": "B", "qty": 12, "s_warehouse": "Gudang - C"}),
    )?;
    let saved: StockEntry = document::get(&mut ctx, &issue.base.name)?;
    assert_eq!(saved.total_outgoing_value, dec(1400));
    assert!(saved.items[0].serial_and_batch_bundle.is_some());
    assert_eq!(batch_quantities(&mut ctx)?, [dec(0), dec(8)]);
    assert_eq!(bin(&mut ctx, "B", "Gudang - C")?, (dec(8), dec(1600)));

    let mut transfer = submit(
        &mut ctx,
        "Material Transfer",
        json!({"item_code": "B", "qty": 3, "s_warehouse": "Gudang - C", "t_warehouse": "Cabang - C"}),
    )?;
    assert_eq!(bin(&mut ctx, "B", "Gudang - C")?, (dec(5), dec(1000)));
    assert_eq!(bin(&mut ctx, "B", "Cabang - C")?, (dec(3), dec(600)));
    assert_eq!(batch_quantities(&mut ctx)?, [dec(0), dec(8)]);

    document::cancel(&mut ctx, &mut transfer)?;
    issue = document::get(&mut ctx, &issue.base.name)?;
    document::cancel(&mut ctx, &mut issue)?;
    assert_eq!(batch_quantities(&mut ctx)?, [dec(10), dec(10)]);
    assert_eq!(bin(&mut ctx, "B", "Gudang - C")?, (dec(20), dec(3000)));
    Ok(())
}

#[test]
fn serial_numbers_carry_their_own_rate_and_status() -> Result<()> {
    setup!(ctx);
    let receipt = |qty: i64, rate: i64| json!({"item_code": "S", "qty": qty, "basic_rate": rate, "t_warehouse": "Gudang - C"});
    submit(&mut ctx, "Material Receipt", receipt(2, 500))?;
    submit(&mut ctx, "Material Receipt", receipt(1, 700))?;
    let third = serial(&mut ctx, "SN-0003")?;
    assert_eq!(
        (text(&third, "warehouse"), text(&third, "status")),
        ("Gudang - C", "Active")
    );

    let item = json!({"item_code": "S", "qty": 1, "s_warehouse": "Gudang - C", "serial_no": "SN-0003"});
    let mut issue = submit(&mut ctx, "Material Issue", item.clone())?;
    let saved: StockEntry = document::get(&mut ctx, &issue.base.name)?;
    assert_eq!(saved.total_outgoing_value, dec(700));
    assert_eq!(bin(&mut ctx, "S", "Gudang - C")?, (dec(2), dec(1000)));
    let third = serial(&mut ctx, "SN-0003")?;
    assert_eq!(
        (text(&third, "warehouse"), text(&third, "status")),
        ("", "Consumed")
    );

    // nomor seri yang sudah keluar tidak bisa dikeluarkan lagi
    let mut again = entry("Material Issue", item)?;
    document::insert(&mut ctx, &mut again)?;
    let error = document::submit(&mut ctx, &mut again).expect_err("sudah keluar");
    assert!(
        error.to_string().contains("does not belong to Warehouse"),
        "{error}"
    );

    issue = document::get(&mut ctx, &issue.base.name)?;
    document::cancel(&mut ctx, &mut issue)?;
    let third = serial(&mut ctx, "SN-0003")?;
    assert_eq!(
        (text(&third, "warehouse"), text(&third, "status")),
        ("Gudang - C", "Active")
    );
    assert_eq!(bin(&mut ctx, "S", "Gudang - C")?, (dec(3), dec(1700)));
    Ok(())
}

#[test]
fn serial_moved_later_blocks_backdating_and_cancel() -> Result<()> {
    setup!(ctx);
    let dated = |ctx: &mut Ctx<'_>, purpose: &str, day: u32, item: Value| -> Result<StockEntry> {
        let mut doc = entry(purpose, item)?;
        doc.set_posting_time = true;
        doc.posting_date = NaiveDate::from_ymd_opt(2026, 12, day);
        document::insert(ctx, &mut doc)?;
        document::submit(ctx, &mut doc)?;
        Ok(doc)
    };
    let received = dated(
        &mut ctx,
        "Material Receipt",
        1,
        json!({"item_code": "S", "qty": 1, "basic_rate": 500, "t_warehouse": "Gudang - C"}),
    )?;
    let moved = |from: &str, to: &str| json!({"item_code": "S", "qty": 1, "s_warehouse": from, "t_warehouse": to, "serial_no": "SN-0001"});
    dated(
        &mut ctx,
        "Material Transfer",
        10,
        moved("Gudang - C", "Cabang - C"),
    )?;
    dated(
        &mut ctx,
        "Material Transfer",
        12,
        moved("Cabang - C", "Gudang - C"),
    )?;

    let issue = json!({"item_code": "S", "qty": 1, "s_warehouse": "Gudang - C", "serial_no": "SN-0001"});
    let error = dated(&mut ctx, "Material Issue", 5, issue).expect_err("sudah bergerak sesudahnya");
    assert!(
        error.to_string().contains("post this backdated transaction"),
        "{error}"
    );

    let mut received: StockEntry = document::get(&mut ctx, &received.base.name)?;
    let error = document::cancel(&mut ctx, &mut received).expect_err("dipakai transaksi sesudahnya");
    assert!(error.to_string().contains("SN-0001 in Stock Entry"), "{error}");
    Ok(())
}

#[test]
fn pick_list_splits_locations_by_batch_and_serial() -> Result<()> {
    setup!(ctx);
    let receipt = |item: &str, qty: i64| json!({"item_code": item, "qty": qty, "basic_rate": 10, "t_warehouse": "Gudang - C"});
    submit(&mut ctx, "Material Receipt", receipt("B", 10))?;
    submit(&mut ctx, "Material Receipt", receipt("B", 10))?;
    submit(&mut ctx, "Material Receipt", receipt("S", 3))?;
    let pick = |location: Value| -> Result<PickList> {
        Ok(serde_json::from_value(
            json!({"company": "_C", "purpose": "Material Transfer", "naming_series": "STO-PICK-.YYYY.-",
            "locations": [location]}),
        )?)
    };

    let mut batches = pick(json!({"item_code": "B", "qty": 12}))?;
    document::insert(&mut ctx, &mut batches)?;
    let rows: Vec<(bool, Decimal)> = batches
        .locations
        .iter()
        .map(|r| (r.batch_no.is_some(), r.stock_qty.normalize()))
        .collect();
    assert_eq!(rows, [(true, dec(10)), (true, dec(2))]);
    assert_ne!(batches.locations[0].batch_no, batches.locations[1].batch_no);

    let mut serials = pick(json!({"item_code": "S", "qty": 2}))?;
    document::insert(&mut ctx, &mut serials)?;
    assert_eq!(
        serials.locations[0].serial_no.as_deref(),
        Some("SN-0001\nSN-0002")
    );
    Ok(())
}

#[test]
fn serial_and_batch_reports() -> Result<()> {
    setup!(ctx);
    let receipt = |item: &str, qty: i64| json!({"item_code": item, "qty": qty, "basic_rate": 10, "t_warehouse": "Gudang - C"});
    submit(&mut ctx, "Material Receipt", receipt("B", 10))?;
    submit(&mut ctx, "Material Receipt", receipt("S", 2))?;

    let filters: Row = serde_json::from_value(
        json!({"from_date": "2026-01-01", "to_date": "2026-12-31", "item_code": "B"}),
    )?;
    let balance = report::run(&mut ctx, "Batch-Wise Balance History", &filters)?;
    assert_eq!(balance.result[0]["bal_qty"], Value::from(10));
    assert_eq!(balance.result[0]["bal_value"], Value::from(100));

    let ledger = report::run(&mut ctx, "Serial No Ledger", &Row::new())?;
    assert_eq!(ledger.result.len(), 2);
    assert_eq!(ledger.result[0]["status"], Value::from("Active"));

    let status = report::run(&mut ctx, "Serial No Status", &Row::new())?;
    assert_eq!(status.result.len(), 2);
    let difference = report::run(&mut ctx, "Stock Qty vs Batch Qty", &Row::new())?;
    assert!(difference.result.is_empty());

    // ledger yang benar: tidak ada yang dilaporkan laporan integritas
    let pair: Row = serde_json::from_value(
        json!({"item_code": "B", "warehouse": "Gudang - C", "show_incorrect_entries": 1}),
    )?;
    let invariant = report::run(&mut ctx, "Stock Ledger Invariant Check", &pair)?;
    assert!(invariant.result.is_empty(), "{:?}", invariant.result);
    let company: Row = serde_json::from_value(json!({"company": "_C"}))?;
    for name in [
        "Stock Ledger Variance",
        "Incorrect Balance Qty After Transaction",
        "Stock and Account Value Comparison",
        "Stock Ledger Entries of Cancelled Vouchers",
    ] {
        let found = report::run(&mut ctx, name, &company)?;
        assert!(found.result.is_empty(), "{name}: {:?}", found.result);
    }
    Ok(())
}

fn run(ctx: &mut Ctx<'_>, name: &str, filters: Value) -> Result<report::ReportResult> {
    report::run(ctx, name, &row(filters)?)
}

#[test]
fn serial_reports_follow_the_ledger_and_the_bundles() -> Result<()> {
    setup!(ctx);
    let receipt = json!({"item_code": "S", "qty": 3, "basic_rate": 100, "t_warehouse": "Gudang - C"});
    let mut first: StockEntry = serde_json::from_value(
        json!({"purpose": "Material Receipt", "stock_entry_type": "Material Receipt", "company": "_C",
        "naming_series": "MAT-STE-.YYYY.-", "set_posting_time": 1, "posting_date": "2026-11-10",
        "posting_time": "08:00:00", "items": [receipt]}),
    )?;
    document::insert(&mut ctx, &mut first)?;
    document::submit(&mut ctx, &mut first)?;
    let issue = submit(
        &mut ctx,
        "Material Issue",
        json!({"item_code": "S", "qty": 1, "s_warehouse": "Gudang - C"}),
    )?;

    // saldo nomor seri sebelum from_date ikut terbawa
    let available = run(
        &mut ctx,
        "Available Serial No",
        json!({"company": "_C", "from_date": "2026-12-01", "to_date": "2026-12-31"}),
    )?;
    assert_eq!(available.result.len(), 1);
    let line = &available.result[0];
    assert_eq!(text(line, "voucher_no"), issue.base.name);
    assert_eq!(number(line, "out_qty"), dec(-1));
    assert_eq!(text(line, "serial_no_number").lines().count(), 1);
    assert_eq!(text(line, "balance_serial_no_number").lines().count(), 2);

    let summary = run(
        &mut ctx,
        "Serial and Batch Summary",
        json!({"company": "_C", "item_code": "S"}),
    )?;
    let quantities: Vec<Decimal> = summary.result.iter().map(|r| number(r, "qty")).collect();
    assert_eq!(quantities, [dec(1), dec(1), dec(1), dec(-1)]);
    let shown: Vec<&str> = summary.columns.iter().map(|c| c.fieldname.as_str()).collect();
    assert!(shown.contains(&"serial_no_number") && !shown.contains(&"batch_no"));
    assert!(!shown.contains(&"item_code"));
    Ok(())
}

#[test]
fn batch_split_tree_lists_children_under_their_root() -> Result<()> {
    setup!(ctx);
    for (name, parent) in [("BT-A", ""), ("BT-A1", "BT-A"), ("BT-A2", "BT-A1"), ("BT-Z", "")] {
        let reference = if parent.is_empty() { "" } else { "STE-1" };
        ctx.store.insert(
            "Batch",
            row(
                json!({"name": name, "batch_id": name, "item": "B", "parent_batch": parent,
                "reference_name": reference, "docstatus": 0}),
            )?,
        )?;
    }
    let tree = |ctx: &mut Ctx<'_>, filters: Value| -> Result<Vec<(String, i64)>> {
        Ok(run(ctx, "Batch Split Tree", filters)?
            .result
            .iter()
            .map(|r| {
                (
                    text(r, "batch_no").to_string(),
                    r.get("indent").and_then(Value::as_i64).unwrap_or(-1),
                )
            })
            .collect())
    };
    let expected = [("BT-A", 0), ("BT-A1", 1), ("BT-A2", 2)].map(|(n, i)| (n.to_string(), i));
    assert_eq!(tree(&mut ctx, json!({}))?, expected);
    assert_eq!(tree(&mut ctx, json!({"item_code": "B"}))?, expected);
    assert_eq!(tree(&mut ctx, json!({"item_code": "S"}))?, []);
    Ok(())
}

fn call(ctx: &mut Ctx<'_>, method: &str, args: Value) -> Result<Value> {
    frappe_core::method::execute(ctx, method, "POST", row(args)?)
}

#[test]
fn batch_balance_nests_batches_under_the_item_row() -> Result<()> {
    setup!(ctx);
    let receipt = |qty: i64, rate: i64| json!({"item_code": "B", "qty": qty, "basic_rate": rate, "t_warehouse": "Gudang - C"});
    submit(&mut ctx, "Material Receipt", receipt(10, 100))?;
    submit(&mut ctx, "Material Receipt", receipt(10, 200))?;
    submit(
        &mut ctx,
        "Material Issue",
        json!({"item_code": "B", "qty": 12, "s_warehouse": "Gudang - C"}),
    )?;
    let balance = run(
        &mut ctx,
        "Serial and Batch Wise Stock Balance",
        json!({"company": "_C", "from_date": "2026-12-01", "to_date": "2026-12-31"}),
    )?;
    // batch pertama habis sehingga hanya batch kedua yang tampil
    assert_eq!(balance.result.len(), 2);
    let (item, batch) = (&balance.result[0], &balance.result[1]);
    assert_eq!(number(item, "bal_qty"), dec(8));
    assert_eq!(number(batch, "bal_qty"), dec(8));
    assert_eq!(number(batch, "bal_val"), dec(1600));
    assert_eq!(number(batch, "in_qty"), dec(10));
    assert_eq!(number(batch, "out_qty"), dec(2));
    assert_eq!(number(batch, "indent"), dec(1));
    assert!(!text(item, "batch_no_number").is_empty());
    Ok(())
}

#[test]
fn incorrect_serial_checks_find_and_fix_orphan_bundles() -> Result<()> {
    setup!(ctx);
    submit(
        &mut ctx,
        "Material Receipt",
        json!({"item_code": "S", "qty": 2, "basic_rate": 100, "t_warehouse": "Gudang - C"}),
    )?;
    let filters = json!({"item_code": "S"});
    let checked = run(&mut ctx, "Incorrect Serial No Valuation", filters)?;
    // tidak ada yang salah: hanya baris saldo
    assert_eq!(checked.result.len(), 1);
    assert_eq!(text(&checked.result[0], "serial_no_number"), "Balance");

    ctx.store.insert(
        "Serial and Batch Bundle",
        row(
            json!({"name": "SABB-YATIM", "company": "_C", "item_code": "S", "warehouse": "Gudang - C",
            "voucher_type": "Stock Entry", "voucher_no": "STE-HILANG", "docstatus": 1, "is_cancelled": 0}),
        )?,
    )?;
    let found = run(
        &mut ctx,
        "Incorrect Serial and Batch Bundle",
        json!({"company": "_C"}),
    )?;
    let names: Vec<&str> = found.result.iter().map(|r| text(r, "name")).collect();
    assert_eq!(names, ["SABB-YATIM"]);

    let fix = "erpnext.stock.report.incorrect_serial_and_batch_bundle.incorrect_serial_and_batch_bundle\
               .fix_sabb_entries";
    call(&mut ctx, fix, json!({"selected_rows": [{"name": "SABB-YATIM"}]}))?;
    let after = run(
        &mut ctx,
        "Incorrect Serial and Batch Bundle",
        json!({"company": "_C"}),
    )?;
    assert!(after.result.is_empty());

    let base = "erpnext.stock.report.serial_and_batch_summary.serial_and_batch_summary";
    let vouchers = call(
        &mut ctx,
        &format!("{base}.get_voucher_type"),
        json!({"txt": "stock entry"}),
    )?;
    assert_eq!(vouchers, json!([["Stock Entry"]]));
    let serials = call(
        &mut ctx,
        &format!("{base}.get_serial_nos"),
        json!({"txt": "0002", "filters": {"item_code": "S"}}),
    )?;
    assert_eq!(serials.as_array().map(Vec::len), Some(1));
    Ok(())
}

#[test]
fn traceability_report_follows_repack_both_ways() -> Result<()> {
    setup!(ctx);
    let add = |ctx: &mut Ctx<'_>, doctype: &str, v: Value| -> Result<()> {
        let mut r = row(v)?;
        r.entry("docstatus").or_insert(Value::from(1));
        ctx.store.insert(doctype, r)
    };
    // penerimaan R -> repack R menjadi F -> pengiriman F (entri ditulis langsung: Repack belum diport)
    add(
        &mut ctx,
        "Purchase Receipt",
        json!({"name": "PR1", "company": "_C", "supplier": "Sumber"}),
    )?;
    add(
        &mut ctx,
        "Delivery Note",
        json!({"name": "DN1", "company": "_C", "customer": "Budi"}),
    )?;
    add(
        &mut ctx,
        "Stock Entry",
        json!({"name": "SE1", "company": "_C", "purpose": "Repack", "fg_completed_qty": 5}),
    )?;
    for (name, item, reference, voucher) in [
        ("RB", "R", "Purchase Receipt", "PR1"),
        ("FB", "F", "Stock Entry", "SE1"),
    ] {
        add(
            &mut ctx,
            "Batch",
            json!({"name": name, "batch_id": name, "item": item, "item_name": item,
                "reference_doctype": reference, "reference_name": voucher}),
        )?;
    }
    for (name, voucher_type, voucher, item, batch, qty) in [
        ("B1", "Purchase Receipt", "PR1", "R", "RB", 10),
        ("B2", "Stock Entry", "SE1", "R", "RB", -10),
        ("B3", "Stock Entry", "SE1", "F", "FB", 5),
        ("B4", "Delivery Note", "DN1", "F", "FB", -2),
    ] {
        let direction = if qty > 0 { "Inward" } else { "Outward" };
        add(
            &mut ctx,
            "Serial and Batch Bundle",
            json!({"name": name, "company": "_C", "item_code": item, "warehouse": "Gudang - C",
                "voucher_type": voucher_type, "voucher_no": voucher, "type_of_transaction": direction,
                "is_cancelled": 0, "posting_datetime": format!("2026-12-22 08:00:0{}", &name[1..])}),
        )?;
        add(
            &mut ctx,
            "Serial and Batch Entry",
            json!({"name": format!("{name}-1"), "parent": name, "parenttype": "Serial and Batch Bundle",
                "parentfield": "entries", "idx": 1, "batch_no": batch, "qty": qty}),
        )?;
    }
    for (name, item, source, target, finished, bundle) in [
        ("D1", "R", "Gudang - C", "", 0, "B2"),
        ("D2", "F", "", "Gudang - C", 1, "B3"),
    ] {
        add(
            &mut ctx,
            "Stock Entry Detail",
            json!({"name": name, "parent": "SE1", "parenttype": "Stock Entry", "parentfield": "items",
                "idx": 1, "item_code": item, "s_warehouse": source, "t_warehouse": target, "qty": 5,
                "is_finished_item": finished, "serial_and_batch_bundle": bundle}),
        )?;
    }

    let trace = |ctx: &mut Ctx<'_>, direction: &str, batch: &str| -> Result<Vec<String>> {
        let filters = row(json!({"batches": [batch], "traceability_direction": direction}))?;
        let found = report::run(ctx, "Serial No and Batch Traceability", &filters)?;
        Ok(found
            .result
            .iter()
            .map(|r| {
                format!(
                    "{} {} {} {} {}{}",
                    number(r, "indent"),
                    text(r, "item_code"),
                    text(r, "batch_no_number"),
                    text(r, "reference_name"),
                    number(r, "qty"),
                    text(r, "supplier").to_string() + text(r, "customer"),
                )
            })
            .collect())
    };
    assert_eq!(
        trace(&mut ctx, "Backward", "FB")?,
        ["0 F FB SE1 5", "1 R RB PR1 10Sumber"]
    );
    assert_eq!(
        trace(&mut ctx, "Forward", "RB")?,
        ["0 F FB SE1 5", "1 R RB SE1 -10", "1 F FB DN1 -2Budi"]
    );
    let error = report::run(&mut ctx, "Serial No and Batch Traceability", &Row::new()).expect_err("filter");
    assert!(error.to_string().contains("at least one filter"), "{error}");
    Ok(())
}

#[test]
fn repack_moves_consumed_value_into_finished_goods() -> Result<()> {
    setup!(ctx);
    for code in ["R", "F"] {
        ctx.store.insert(
            "Item",
            row(
                json!({"name": code, "item_code": code, "item_name": code, "is_stock_item": 1,
                "stock_uom": "Nos", "valuation_method": "FIFO", "docstatus": 0}),
            )?,
        )?;
    }
    submit(
        &mut ctx,
        "Material Receipt",
        json!({"item_code": "R", "t_warehouse": "Gudang - C", "qty": 10, "basic_rate": 600}),
    )?;
    let repack = |finished: bool| -> Result<StockEntry> {
        Ok(serde_json::from_value(
            json!({"purpose": "Repack", "stock_entry_type": "Repack", "company": "_C",
            "naming_series": "MAT-STE-.YYYY.-", "from_warehouse": "Gudang - C", "to_warehouse": "Cabang - C",
            "items": [{"item_code": "R", "qty": 10}, {"item_code": "F", "qty": 4,
                "is_finished_item": i32::from(finished), "t_warehouse": "Cabang - C"}]}),
        )?)
    };
    let error = document::insert(&mut ctx, &mut repack(false)?).expect_err("tanpa barang jadi");
    assert!(error.to_string().contains("Finished Item"), "{error}");

    let mut doc = repack(true)?;
    document::insert(&mut ctx, &mut doc)?;
    document::submit(&mut ctx, &mut doc)?;
    let doc: StockEntry = document::get(&mut ctx, &doc.base.name)?;
    assert_eq!(
        (
            doc.items[1].basic_rate,
            doc.total_incoming_value,
            doc.value_difference
        ),
        (Decimal::from(1500), Decimal::from(6000), Decimal::ZERO)
    );
    let entries = ctx
        .store
        .find("Stock Ledger Entry", &[("item_code", Value::from("F"))])?;
    assert_eq!(number(&entries[0], "stock_value"), Decimal::from(6000));
    let mut doc = doc;
    document::cancel(&mut ctx, &mut doc)?;
    let left = ctx.store.find(
        "Stock Ledger Entry",
        &[("item_code", Value::from("F")), ("is_cancelled", Value::from(0))],
    )?;
    assert!(left.is_empty());
    Ok(())
}
