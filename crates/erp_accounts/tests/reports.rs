//! Laporan Accounts (General Ledger, Trial Balance, Balance Sheet, Profit and Loss, Accounts Receivable/Payable)
//! dijalankan lewat kerangka `frappe_core::report` atas jurnal nyata.

use erp_accounts::{JournalEntry, PeriodClosingVoucher};
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::report::{self, ReportResult};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, document, test_store};

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_accounts::register(&mut reg)?;
    erp_party::register(&mut reg)?;
    Ok(reg)
}

fn row(v: Value) -> Result<Row> {
    Ok(serde_json::from_value(v)?)
}

fn fixtures(ctx: &mut Ctx<'_>) -> Result<()> {
    let company =
        json!({"name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR", "docstatus": 0});
    ctx.store.insert("Company", row(company)?)?;
    for year in ["2025", "2026"] {
        ctx.store.insert(
            "Fiscal Year",
            row(json!({"name": year, "year_start_date": format!("{year}-01-01"),
                "year_end_date": format!("{year}-12-31"), "disabled": 0, "docstatus": 0}))?,
        )?;
    }
    ctx.store.insert(
        "Cost Center",
        row(
            json!({"name": "Main - C", "cost_center_name": "Main", "company": "_C", "is_group": 0,
            "docstatus": 0, "lft": 1, "rgt": 2}),
        )?,
    )?;
    // (nama, induk, root_type, account_type, lft, rgt)
    let accounts = [
        ("Aset", "", "Asset", "", 1, 6),
        ("Kas", "Aset", "Asset", "Cash", 2, 3),
        ("Piutang", "Aset", "Asset", "Receivable", 4, 5),
        ("Kewajiban", "", "Liability", "", 7, 10),
        ("Hutang", "Kewajiban", "Liability", "Payable", 8, 9),
        ("Ekuitas", "", "Equity", "", 11, 14),
        ("Surplus", "Ekuitas", "Equity", "", 12, 13),
        ("Pendapatan", "", "Income", "", 15, 18),
        ("Penjualan", "Pendapatan", "Income", "", 16, 17),
        ("Beban", "", "Expense", "", 19, 22),
        ("HPP", "Beban", "Expense", "", 20, 21),
    ];
    for (name, parent, root, kind, lft, rgt) in accounts {
        let report = if matches!(root, "Income" | "Expense") {
            "Profit and Loss"
        } else {
            "Balance Sheet"
        };
        let parent = if parent.is_empty() {
            Value::Null
        } else {
            Value::from(format!("{parent} - C"))
        };
        ctx.store.insert(
            "Account",
            row(
                json!({"name": format!("{name} - C"), "account_name": name, "company": "_C",
                "parent_account": parent, "is_group": i64::from(rgt - lft > 1), "root_type": root,
                "report_type": report, "account_type": kind, "account_currency": "IDR", "docstatus": 0,
                "lft": lft, "rgt": rgt}),
            )?,
        )?;
    }
    Ok(())
}

macro_rules! setup {
    ($ctx:ident) => {
        let reg = registry()?;
        let mut store = test_store(&reg)?;
        let mut $ctx = Ctx::new(&mut *store, &reg, "Administrator");
        $ctx.clock = || {
            NaiveDate::from_ymd_opt(2026, 12, 22)
                .and_then(|d| d.and_hms_opt(8, 0, 0))
                .unwrap_or_default()
        };
        fixtures(&mut $ctx)?;
        $ctx.flags.ignore_links = true; // Customer dan Currency belum dibuat
    };
}

fn submit_journal(ctx: &mut Ctx<'_>, date: &str, accounts: Value) -> Result<String> {
    let mut je: JournalEntry = serde_json::from_value(json!({
        "voucher_type": "Journal Entry", "company": "_C", "naming_series": "ACC-JV-.YYYY.-",
        "posting_date": date, "accounts": accounts}))?;
    document::insert(ctx, &mut je)?;
    document::submit(ctx, &mut je)?;
    Ok(je.base.name)
}

fn journal(ctx: &mut Ctx<'_>, date: &str, debit: &str, credit: &str, amount: f64) -> Result<String> {
    submit_journal(
        ctx,
        date,
        json!([
            {"account": debit, "debit_in_account_currency": amount, "cost_center": "Main - C"},
            {"account": credit, "credit_in_account_currency": amount, "cost_center": "Main - C"},
        ]),
    )
}

/// Penjualan 2025 300 (belum ditutup), penjualan 2026 1000, beban 2026 400.
fn ledger(ctx: &mut Ctx<'_>) -> Result<()> {
    journal(ctx, "2025-06-01", "Kas - C", "Penjualan - C", 300.0)?;
    journal(ctx, "2026-03-01", "Kas - C", "Penjualan - C", 1000.0)?;
    journal(ctx, "2026-04-01", "HPP - C", "Kas - C", 400.0)?;
    Ok(())
}

fn close_2025(ctx: &mut Ctx<'_>) -> Result<()> {
    let mut pcv: PeriodClosingVoucher = serde_json::from_value(json!({
        "company": "_C", "fiscal_year": "2025", "period_start_date": "2025-01-01",
        "period_end_date": "2025-12-31", "closing_account_head": "Surplus - C", "remarks": "tutup buku",
        "transaction_date": "2025-12-31",
    }))?;
    document::insert(ctx, &mut pcv)?;
    document::submit(ctx, &mut pcv)
}

fn filters(v: Value) -> Result<Row> {
    row(v)
}

fn text(r: &Row, k: &str) -> String {
    r.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

/// Angka sel dibulatkan ke rupiah.
fn amt(r: &Row, k: &str) -> i64 {
    r.get(k).and_then(Value::as_f64).unwrap_or(0.0).round() as i64
}

fn find<'r>(out: &'r ReportResult, account: &str) -> Option<&'r Row> {
    out.result.iter().find(|r| text(r, "account") == account)
}

fn values(out: &ReportResult, account: &str, keys: &[&str]) -> Vec<i64> {
    find(out, account).map_or_else(Vec::new, |r| keys.iter().map(|k| amt(r, k)).collect())
}

fn accounts(out: &ReportResult) -> Vec<String> {
    out.result.iter().map(|r| text(r, "account")).collect()
}

fn message<T: std::fmt::Debug>(r: Result<T>) -> String {
    match r {
        Err(e) => e.to_string(),
        Ok(v) => panic!("expected error, got {v:?}"),
    }
}

const TB: [&str; 6] = [
    "opening_debit",
    "opening_credit",
    "debit",
    "credit",
    "closing_debit",
    "closing_credit",
];

#[test]
fn general_ledger_running_balance() -> Result<()> {
    setup!(ctx);
    ledger(&mut ctx)?;
    let f = filters(
        json!({"company": "_C", "from_date": "2026-01-01", "to_date": "2026-12-31",
        "account": ["Kas - C"], "categorize_by": ""}),
    )?;
    let out = report::run(&mut ctx, "General Ledger", &f)?;
    let rows: Vec<(String, i64, i64, i64)> = out
        .result
        .iter()
        .map(|r| {
            (
                text(r, "account"),
                amt(r, "debit"),
                amt(r, "credit"),
                amt(r, "balance"),
            )
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            ("'Opening'".to_string(), 300, 0, 300),
            ("Kas - C".to_string(), 1000, 0, 1300),
            ("Kas - C".to_string(), 0, 400, 900),
            ("'Total'".to_string(), 1000, 400, 600),
            ("'Closing (Opening + Total)'".to_string(), 1300, 400, 900),
        ]
    );
    // dikelompokkan per akun: satu blok Kas dengan pembuka/total/penutup sendiri
    let f = filters(
        json!({"company": "_C", "from_date": "2026-01-01", "to_date": "2026-12-31",
        "categorize_by": "Categorize by Account"}),
    )?;
    let out = report::run(&mut ctx, "General Ledger", &f)?;
    let labels = accounts(&out);
    assert_eq!(labels.first().map(String::as_str), Some("'Opening'"));
    assert_eq!(
        labels
            .iter()
            .filter(|a| *a == "'Closing (Opening + Total)'")
            .count(),
        4
    );

    let missing = filters(json!({"company": "_C", "from_date": "2026-01-01"}))?;
    assert_eq!(
        message(report::run(&mut ctx, "General Ledger", &missing)),
        "<strong>From Date</strong> and <strong>To Date</strong> are mandatory"
    );
    Ok(())
}

#[test]
fn trial_balance_without_closing() -> Result<()> {
    setup!(ctx);
    ledger(&mut ctx)?;
    let f = filters(json!({"company": "_C", "fiscal_year": "2026"}))?;
    let out = report::run(&mut ctx, "Trial Balance", &f)?;
    assert_eq!(
        accounts(&out),
        vec!["Kas - C", "Penjualan - C", "HPP - C", "'Total'"]
    );
    assert_eq!(values(&out, "Kas - C", &TB), vec![300, 0, 1000, 400, 1300, 400]);
    // laba rugi tahun lalu tidak dibawa ke saldo pembuka
    assert_eq!(values(&out, "Penjualan - C", &TB), vec![0, 0, 0, 1000, 0, 1000]);
    assert_eq!(values(&out, "HPP - C", &TB), vec![0, 0, 400, 0, 400, 0]);
    assert_eq!(values(&out, "'Total'", &TB), vec![300, 0, 1400, 1400, 1700, 1400]);
    assert_eq!(out.columns.len(), 10);

    // saldo neto dan akun grup
    let f = filters(
        json!({"company": "_C", "fiscal_year": "2026", "show_net_values": 1,
        "show_group_accounts": 1}),
    )?;
    let out = report::run(&mut ctx, "Trial Balance", &f)?;
    assert_eq!(
        accounts(&out),
        vec![
            "Aset - C",
            "Kas - C",
            "Pendapatan - C",
            "Penjualan - C",
            "Beban - C",
            "HPP - C",
            "'Total'"
        ]
    );
    assert_eq!(values(&out, "Kas - C", &TB), vec![300, 0, 1000, 400, 900, 0]);
    assert_eq!(values(&out, "Aset - C", &TB), vec![300, 0, 1000, 400, 900, 0]);
    // total hanya akar
    assert_eq!(values(&out, "'Total'", &TB), vec![300, 0, 1400, 1400, 1300, 1000]);
    let kas = find(&out, "Kas - C").map(|r| (r.get("indent").cloned(), text(r, "parent_account")));
    assert_eq!(kas, Some((Some(json!(1)), "Aset - C".to_string())));

    // tanggal di luar tahun buku dikembalikan ke batasnya
    let f = filters(
        json!({"company": "_C", "fiscal_year": "2026", "from_date": "2025-12-01",
        "to_date": "2026-06-30"}),
    )?;
    let out = report::run(&mut ctx, "Trial Balance", &f)?;
    assert_eq!(
        out.message.as_deref(),
        Some("From Date should be within the Fiscal Year. Assuming From Date = 01-01-2026")
    );
    let f = filters(json!({"company": "_C"}))?;
    assert_eq!(
        message(report::run(&mut ctx, "Trial Balance", &f)),
        "Fiscal Year None is required"
    );
    Ok(())
}

#[test]
fn trial_balance_and_balance_sheet_after_closing() -> Result<()> {
    setup!(ctx);
    ledger(&mut ctx)?;
    close_2025(&mut ctx)?;
    let f = filters(json!({"company": "_C", "fiscal_year": "2026"}))?;
    let out = report::run(&mut ctx, "Trial Balance", &f)?;
    assert_eq!(values(&out, "Kas - C", &TB), vec![300, 0, 1000, 400, 1300, 400]);
    assert!(find(&out, "Surplus - C").is_none());
    // saldo Laba Rugi di Account Closing Balance ikut dibawa (hanya GL yang dibatasi awal tahun)
    assert_eq!(values(&out, "Penjualan - C", &TB), vec![0, 300, 0, 1000, 0, 1300]);
    let f = filters(json!({"company": "_C", "fiscal_year": "2026",
        "with_period_closing_entry_for_opening": 1}))?;
    let out = report::run(&mut ctx, "Trial Balance", &f)?;
    assert_eq!(values(&out, "Surplus - C", &TB), vec![0, 300, 0, 0, 0, 300]);
    assert_eq!(
        values(&out, "Penjualan - C", &TB),
        vec![300, 300, 0, 1000, 300, 1300]
    );
    assert_eq!(
        values(&out, "'Total'", &TB),
        vec![600, 600, 1400, 1400, 2000, 2000]
    );

    let f = filters(
        json!({"company": "_C", "from_fiscal_year": "2026", "to_fiscal_year": "2026",
        "periodicity": "Yearly", "accumulated_values": 1}),
    )?;
    let out = report::run(&mut ctx, "Balance Sheet", &f)?;
    assert_eq!(
        accounts(&out),
        vec![
            "Aset - C",
            "Kas - C",
            "'Total Asset (Debit)'",
            "",
            "Ekuitas - C",
            "Surplus - C",
            "'Total Equity (Credit)'",
            "",
            "'Provisional Profit / Loss (Credit)'",
            "'Total (Credit)'",
        ]
    );
    let key = ["dec_2026"];
    assert_eq!(values(&out, "Kas - C", &key), vec![900]);
    assert_eq!(values(&out, "'Total Equity (Credit)'", &key), vec![300]);
    assert_eq!(
        values(&out, "'Provisional Profit / Loss (Credit)'", &key),
        vec![600]
    );
    assert_eq!(values(&out, "'Total (Credit)'", &key), vec![900]);
    assert_eq!(out.message, None);
    Ok(())
}

#[test]
fn balance_sheet_and_profit_and_loss() -> Result<()> {
    setup!(ctx);
    ledger(&mut ctx)?;
    let f = filters(
        json!({"company": "_C", "from_fiscal_year": "2026", "to_fiscal_year": "2026",
        "periodicity": "Yearly"}),
    )?;
    let out = report::run(&mut ctx, "Balance Sheet", &f)?;
    assert_eq!(
        accounts(&out),
        vec![
            "Aset - C",
            "Kas - C",
            "'Total Asset (Debit)'",
            "",
            "'Provisional Profit / Loss (Credit)'",
            "'Total (Credit)'",
        ]
    );
    let key = ["dec_2026"];
    // tanpa accumulated_values hanya mutasi periode; saldo sebelum periode di opening_balance
    assert_eq!(
        values(&out, "Aset - C", &["dec_2026", "opening_balance"]),
        vec![600, 300]
    );
    assert_eq!(
        values(&out, "'Provisional Profit / Loss (Credit)'", &key),
        vec![600]
    );
    assert_eq!(
        out.message.as_deref(),
        Some("Previous Financial Year is not closed")
    );
    assert_eq!(
        out.columns
            .iter()
            .map(|c| c.fieldname.as_str())
            .collect::<Vec<_>>(),
        vec!["account", "acc_name", "acc_number", "currency", "dec_2026"]
    );
    let mut accumulated = f.clone();
    accumulated.insert("accumulated_values".into(), json!(1));
    let out = report::run(&mut ctx, "Balance Sheet", &accumulated)?;
    assert_eq!(
        accounts(&out),
        vec![
            "Aset - C",
            "Kas - C",
            "'Total Asset (Debit)'",
            "",
            "'Unclosed Fiscal Years Profit / Loss (Credit)'",
            "'Provisional Profit / Loss (Credit)'",
            "'Total (Credit)'",
        ]
    );
    assert_eq!(values(&out, "Kas - C", &key), vec![900]);
    assert_eq!(
        values(&out, "'Unclosed Fiscal Years Profit / Loss (Credit)'", &key),
        vec![300]
    );
    assert_eq!(
        values(&out, "'Provisional Profit / Loss (Credit)'", &key),
        vec![600]
    );
    assert_eq!(values(&out, "'Total (Credit)'", &key), vec![900]);

    let out = report::run(&mut ctx, "Profit and Loss Statement", &f)?;
    assert_eq!(
        accounts(&out),
        vec![
            "Pendapatan - C",
            "Penjualan - C",
            "'Total Income (Credit)'",
            "",
            "Beban - C",
            "HPP - C",
            "'Total Expense (Debit)'",
            "",
            "'Profit for the year'",
        ]
    );
    assert_eq!(values(&out, "Penjualan - C", &key), vec![1000]);
    assert_eq!(values(&out, "'Total Expense (Debit)'", &key), vec![400]);
    assert_eq!(values(&out, "'Profit for the year'", &key), vec![600]);

    // kuartalan: penjualan di Q1, beban di Q2
    let f = filters(
        json!({"company": "_C", "from_fiscal_year": "2026", "to_fiscal_year": "2026",
        "periodicity": "Quarterly"}),
    )?;
    let out = report::run(&mut ctx, "Profit and Loss Statement", &f)?;
    let keys = ["mar_2026", "jun_2026", "sep_2026", "dec_2026", "total"];
    assert_eq!(
        values(&out, "'Profit for the year'", &keys),
        vec![1000, -400, 0, 0, 600]
    );
    let labels: Vec<&str> = out.columns.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(
        labels[4..],
        [
            "Jan 26-Mar 26",
            "Apr 26-Jun 26",
            "Jul 26-Sep 26",
            "Oct 26-Dec 26",
            "Total"
        ]
    );
    Ok(())
}

#[test]
fn accounts_receivable_ageing() -> Result<()> {
    setup!(ctx);
    let invoice = |party: &str, amount: f64| {
        json!([
            {"account": "Piutang - C", "party_type": "Customer", "party": party,
                "debit_in_account_currency": amount, "cost_center": "Main - C"},
            {"account": "Penjualan - C", "credit_in_account_currency": amount, "cost_center": "Main - C"},
        ])
    };
    let first = submit_journal(&mut ctx, "2026-09-01", invoice("Budi", 1_000_000.0))?;
    let second = submit_journal(&mut ctx, "2026-12-01", invoice("Ani", 500_000.0))?;
    submit_journal(
        &mut ctx,
        "2026-10-01",
        json!([
            {"account": "Kas - C", "debit_in_account_currency": 400_000, "cost_center": "Main - C"},
            {"account": "Piutang - C", "party_type": "Customer", "party": "Budi",
                "credit_in_account_currency": 400_000, "cost_center": "Main - C",
                "reference_type": "Journal Entry", "reference_name": first},
        ]),
    )?;
    let f = filters(
        json!({"company": "_C", "report_date": "2026-12-22", "age_as_on": "Report Date",
        "ageing_based_on": "Posting Date"}),
    )?;
    let out = report::run(&mut ctx, "Accounts Receivable", &f)?;
    let rows: Vec<(String, String, Vec<i64>)> = out
        .result
        .iter()
        .map(|r| {
            let keys = [
                "invoiced",
                "paid",
                "credit_note",
                "outstanding",
                "age",
                "range0",
                "range1",
                "range2",
                "range3",
                "range4",
                "range5",
            ];
            (
                text(r, "voucher_no"),
                text(r, "party"),
                keys.iter().map(|k| amt(r, k)).collect(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            (
                first.clone(),
                "Budi".to_string(),
                vec![1_000_000, 400_000, 0, 600_000, 112, 0, 0, 0, 0, 600_000, 0]
            ),
            (
                second,
                "Ani".to_string(),
                vec![500_000, 0, 0, 500_000, 21, 0, 500_000, 0, 0, 0, 0]
            ),
        ]
    );
    let labels: Vec<&str> = out.columns.iter().map(|c| c.label.as_str()).collect();
    for label in ["<0", "0-30", "31-60", "61-90", "91-120", "121-Above"] {
        assert!(labels.contains(&label), "{label}");
    }
    // per pihak dan tanggal laporan sebelum faktur kedua
    let f = filters(
        json!({"company": "_C", "report_date": "2026-11-30", "age_as_on": "Report Date",
        "party_type": "Customer", "party": ["Budi"]}),
    )?;
    let out = report::run(&mut ctx, "Accounts Receivable", &f)?;
    assert_eq!(
        out.result
            .iter()
            .map(|r| (text(r, "voucher_no"), amt(r, "outstanding")))
            .collect::<Vec<_>>(),
        vec![(first.clone(), 600_000)]
    );
    // future payments: pelunasan sesudah tanggal laporan tampil di kolom terpisah
    let early = filters(
        json!({"company": "_C", "report_date": "2026-09-30", "age_as_on": "Report Date",
        "show_future_payments": 1}),
    )?;
    let out = report::run(&mut ctx, "Accounts Receivable", &early)?;
    let future: Vec<(String, i64, i64, i64, String)> = out
        .result
        .iter()
        .map(|r| {
            (
                text(r, "voucher_no"),
                amt(r, "outstanding"),
                amt(r, "future_amount"),
                amt(r, "remaining_balance"),
                text(r, "future_ref"),
            )
        })
        .collect();
    assert_eq!(
        future,
        vec![(first, 1_000_000, 400_000, 600_000, "/2026-10-01".to_string())]
    );
    // group by party: subtotal per pihak lalu Total
    let grouped = filters(
        json!({"company": "_C", "report_date": "2026-12-22", "age_as_on": "Report Date",
        "group_by_party": 1}),
    )?;
    let out = report::run(&mut ctx, "Accounts Receivable", &grouped)?;
    assert_eq!(
        out.result
            .iter()
            .map(|r| (text(r, "party"), amt(r, "outstanding"), amt(r, "bold")))
            .collect::<Vec<_>>(),
        vec![
            ("Ani".to_string(), 500_000, 0),
            ("Ani".to_string(), 500_000, 1),
            (String::new(), 0, 0),
            ("Budi".to_string(), 600_000, 0),
            ("Budi".to_string(), 600_000, 1),
            (String::new(), 0, 0),
            ("Total".to_string(), 1_100_000, 1),
        ]
    );
    // Accounts Payable: tidak ada akun hutang bersaldo
    let out = report::run(&mut ctx, "Accounts Payable", &f)?;
    assert!(out.result.is_empty());
    let f = filters(json!({"company": "_C", "for_revaluation_journals": 1}))?;
    assert_eq!(
        message(report::run(&mut ctx, "Accounts Receivable", &f)),
        "Filter for_revaluation_journals is not supported yet"
    );
    Ok(())
}

/// Ringkasan per pelanggan: saldo awal, tagihan, pembayaran, dan akun penyesuaian terpisah.
#[test]
fn customer_ledger_summary_with_adjustment() -> Result<()> {
    setup!(ctx);
    let values = [("account_type", Value::from("Expense Account"))];
    frappe_core::store::set_value(ctx.store, "Account", "HPP - C", &values)?;
    ctx.store.insert(
        "Customer",
        row(json!({"name": "Budi", "customer_name": "Budi", "docstatus": 0}))?,
    )?;
    let receivable = |side: &str, amount: f64| {
        let mut line = json!({"account": "Piutang - C", "party_type": "Customer", "party": "Budi",
            "cost_center": "Main - C"});
        line[side] = Value::from(amount);
        line
    };
    let line = |account: &str, side: &str, amount: f64| {
        let mut line = json!({"account": account, "cost_center": "Main - C"});
        line[side] = Value::from(amount);
        line
    };
    let (debit, credit) = ("debit_in_account_currency", "credit_in_account_currency");
    for (date, accounts) in [
        (
            "2026-09-01",
            json!([
                receivable(debit, 1_000_000.0),
                line("Penjualan - C", credit, 1_000_000.0)
            ]),
        ),
        (
            "2026-11-01",
            json!([
                line("Kas - C", debit, 90_000.0),
                line("HPP - C", debit, 10_000.0),
                receivable(credit, 100_000.0)
            ]),
        ),
        (
            "2026-12-01",
            json!([
                receivable(debit, 500_000.0),
                line("Penjualan - C", credit, 500_000.0)
            ]),
        ),
    ] {
        submit_journal(&mut ctx, date, accounts)?;
    }
    let f = filters(json!({"company": "_C", "from_date": "2026-10-01", "to_date": "2026-12-31"}))?;
    let out = report::run(&mut ctx, "Customer Ledger Summary", &f)?;
    let found = out.result.iter().find(|r| text(r, "party") == "Budi");
    let keys = [
        "opening_balance",
        "invoiced_amount",
        "paid_amount",
        "adj_hpp___c",
        "closing_balance",
    ];
    let got: Vec<i64> = found.map_or_else(Vec::new, |r| keys.iter().map(|k| amt(r, k)).collect());
    assert_eq!(got, vec![1_000_000, 500_000, 90_000, 10_000, 1_400_000]);
    assert_eq!(found.map(|r| text(r, "dr_or_cr")).as_deref(), Some("Dr"));
    Ok(())
}

/// Arus kas: laba tahun berjalan dan perubahan piutang sama dengan perubahan kas.
#[test]
fn cash_flow_matches_cash_movement() -> Result<()> {
    setup!(ctx);
    ledger(&mut ctx)?;
    submit_journal(
        &mut ctx,
        "2026-05-01",
        json!([
            {"account": "Piutang - C", "party_type": "Customer", "party": "Budi",
                "debit_in_account_currency": 250, "cost_center": "Main - C"},
            {"account": "Penjualan - C", "credit_in_account_currency": 250, "cost_center": "Main - C"},
        ]),
    )?;
    let f = filters(
        json!({"company": "_C", "filter_based_on": "Fiscal Year", "from_fiscal_year": "2026",
        "to_fiscal_year": "2026", "periodicity": "Yearly", "show_opening_and_closing_balance": 1}),
    )?;
    let out = report::run(&mut ctx, "Cash Flow", &f)?;
    let value = |section: &str| {
        out.result
            .iter()
            .find(|r| text(r, "section") == section)
            .map(|r| amt(r, "dec_2026"))
    };
    assert_eq!(value("'Profit for the year'"), Some(850));
    assert_eq!(value("Net Change in Accounts Receivable"), Some(-250));
    assert_eq!(value("'Net Change in Cash'"), Some(600));
    assert_eq!(value("Opening"), Some(300));
    assert_eq!(value("Closing (Opening + Total)"), Some(900));
    Ok(())
}

/// Rasio dari neraca dan laba rugi; pembagi nol menghasilkan 0.
#[test]
fn financial_ratios_from_statements() -> Result<()> {
    setup!(ctx);
    ledger(&mut ctx)?;
    let f = filters(
        json!({"company": "_C", "from_fiscal_year": "2026", "to_fiscal_year": "2026",
        "periodicity": "Yearly"}),
    )?;
    let out = report::run(&mut ctx, "Financial Ratios", &f)?;
    let value = |ratio: &str| {
        out.result
            .iter()
            .find(|r| text(r, "ratio") == ratio)
            .and_then(|r| r.get("dec_2026").and_then(Value::as_f64))
    };
    assert_eq!(value("Current Ratio"), Some(0.0));
    assert_eq!(value("Gross Profit Ratio"), Some(1.0));
    assert_eq!(value("Net Profit Ratio"), Some(0.6));
    Ok(())
}

/// Profitability Analysis, saldo per dimensi, dan laba kotor/bersih dari jurnal yang sama.
#[test]
fn profit_reports_by_cost_center() -> Result<()> {
    setup!(ctx);
    ledger(&mut ctx)?;
    let f = filters(json!({"company": "_C", "based_on": "Cost Center", "fiscal_year": "2026"}))?;
    let out = report::run(&mut ctx, "Profitability Analysis", &f)?;
    assert_eq!(
        values(&out, "Main - C", &["income", "expense", "gross_profit_loss"]),
        vec![1000, 400, 600]
    );
    assert_eq!(
        values(&out, "'Total'", &["income", "expense", "gross_profit_loss"]),
        vec![1000, 400, 600]
    );

    let f = filters(
        json!({"company": "_C", "dimension": "Cost Center", "fiscal_year": "2026",
        "from_date": "2026-01-01", "to_date": "2026-12-31"}),
    )?;
    let out = report::run(&mut ctx, "Dimension-wise Accounts Balance Report", &f)?;
    assert_eq!(
        values(&out, "Penjualan - C", &["main___c", "total"]),
        vec![-1000, -1000]
    );
    assert_eq!(values(&out, "Beban - C", &["total"]), vec![400]);

    let f = filters(
        json!({"company": "_C", "filter_based_on": "Fiscal Year", "from_fiscal_year": "2026",
        "to_fiscal_year": "2026", "periodicity": "Yearly"}),
    )?;
    let out = report::run(&mut ctx, "Gross and Net Profit Report", &f)?;
    assert_eq!(accounts(&out)[0], "'Nothing is included in gross'");
    assert_eq!(values(&out, "'Net Profit'", &["dec_2026"]), vec![600]);
    Ok(())
}

#[test]
fn bisect_walks_the_date_tree() -> Result<()> {
    setup!(ctx);
    ledger(&mut ctx)?;
    frappe_core::single::set_value(
        &mut ctx,
        "Bisect Accounting Statements",
        &[
            ("company", Value::from("_C")),
            ("algorithm", Value::from("BFS")),
            ("from_date", Value::from("2026-03-01 00:00:00")),
            ("to_date", Value::from("2026-03-04 00:00:00")),
        ],
    )?;
    let at = |state: &Value| {
        (
            state["current_node"].as_str().unwrap_or("").to_string(),
            state["p_l_summary"].as_f64().unwrap_or(-1.0).round() as i64,
        )
    };
    let root = erp_accounts::tools::build_tree(&mut ctx)?;
    assert_eq!(at(&root), ("1".to_string(), 1000));
    assert_eq!(ctx.store.find("Bisect Nodes", &[])?.len(), 7);
    let left = erp_accounts::tools::step(&mut ctx, "left_child")?;
    assert_eq!(at(&left), ("2".to_string(), 1000));
    let right = erp_accounts::tools::step(&mut ctx, "right_child")?;
    assert_eq!(at(&right), ("5".to_string(), 0));
    let end = erp_accounts::tools::step(&mut ctx, "left_child")?;
    assert_eq!(end["message"], "No more children on Left");
    let up = erp_accounts::tools::step(&mut ctx, "root")?;
    assert_eq!(at(&up), ("2".to_string(), 1000));
    Ok(())
}

#[test]
fn tax_withholding_reports_group_entries() -> Result<()> {
    setup!(ctx);
    for (name, date, amount, status) in [
        ("TWE-1", "2026-03-01", 1000, "Settled"),
        ("TWE-2", "2026-04-01", 500, "Settled"),
        ("TWE-3", "2026-04-02", 700, "Duplicate"),
    ] {
        ctx.store.insert(
            "Tax Withholding Entry",
            row(
                json!({"name": name, "company": "_C", "party_type": "Supplier", "party": "PT Sumber",
                "tax_withholding_category": "PPh 23", "tax_id": "01", "taxable_amount": amount, "tax_rate": 2,
                "withholding_amount": amount / 50, "withholding_doctype": "Journal Entry",
                "withholding_name": name, "withholding_date": date, "status": status, "docstatus": 1}),
            )?,
        )?;
    }
    ctx.store.insert(
        "Supplier",
        row(
            json!({"name": "PT Sumber", "supplier_name": "PT Sumber", "supplier_type": "Company",
            "docstatus": 0}),
        )?,
    )?;
    let f = filters(json!({"company": "_C", "from_date": "2026-01-01", "to_date": "2026-12-31"}))?;
    let detail = report::run(&mut ctx, "Tax Withholding Details", &f)?;
    let names: Vec<String> = detail
        .result
        .iter()
        .take(2)
        .map(|r| text(r, "withholding_name"))
        .collect();
    assert_eq!(names, ["TWE-1", "TWE-2"]);
    assert_eq!(text(&detail.result[0], "party_entity_type"), "Company");
    let summary = report::run(&mut ctx, "TDS Computation Summary", &f)?;
    let first = &summary.result[0];
    assert_eq!((amt(first, "total_amount"), amt(first, "tax_amount")), (1500, 30));
    assert!(summary.result.len() <= 2, "satu baris data ditambah baris total");
    Ok(())
}

#[test]
fn consolidated_trial_balance_of_one_company_matches() -> Result<()> {
    setup!(ctx);
    ledger(&mut ctx)?;
    let f = filters(json!({"company": ["_C"], "fiscal_year": "2026", "show_group_accounts": 1}))?;
    let out = report::run(&mut ctx, "Consolidated Trial Balance", &f)?;
    assert_eq!(values(&out, "Kas - C", &TB), vec![300, 0, 1000, 400, 1300, 400]);
    assert_eq!(values(&out, "'Total'", &TB), vec![300, 0, 1400, 1400, 1700, 1400]);
    Ok(())
}
