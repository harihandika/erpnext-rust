//! Bagian dasar `AccountsController` (TRX-04-001, TRX-08-001): kurs, mata uang price list, jadwal pembayaran dari
//! template dan dari order, jatuh tempo, tahun buku, pihak, dan job `update_invoice_status`.
//!
//! Skenario mengikuti `erpnext/controllers/tests/test_accounts_controller.py`,
//! `setup/doctype/currency_exchange/test_currency_exchange.py`, dan `test_payment_terms_template.py`; Sales
//! Invoice/Sales Order di sini DocType uji kecil (DocType aslinya ada di crate modul).

use erp_transactions::accounts_controller::{
    ensure_supplier_is_not_blocked, set_price_list_currency, update_invoice_status,
    validate_date_with_fiscal_year, validate_price_list, validate_qty_is_not_zero,
};
use erp_transactions::exchange::{Side, get_exchange_rate};
use erp_transactions::party::validate_party;
use erp_transactions::payment_schedule::validate_all_documents_schedule;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, single, store, test_store};

const DOCTYPES: &[&str] = &[
    r#"{"name": "Purchase Invoice", "module": "Test", "autoname": "Prompt", "is_submittable": 1, "fields": [
        {"fieldname": "company", "fieldtype": "Link", "options": "Company"},
        {"fieldname": "supplier", "fieldtype": "Data"}, {"fieldname": "posting_date", "fieldtype": "Date"},
        {"fieldname": "due_date", "fieldtype": "Date"}, {"fieldname": "status", "fieldtype": "Data"},
        {"fieldname": "currency", "fieldtype": "Data"}, {"fieldname": "party_account_currency", "fieldtype": "Data"},
        {"fieldname": "disable_rounded_total", "fieldtype": "Check"},
        {"fieldname": "grand_total", "fieldtype": "Currency"}, {"fieldname": "rounded_total", "fieldtype": "Currency"},
        {"fieldname": "base_grand_total", "fieldtype": "Currency"},
        {"fieldname": "base_rounded_total", "fieldtype": "Currency"},
        {"fieldname": "outstanding_amount", "fieldtype": "Currency"},
        {"fieldname": "credit_to", "fieldtype": "Data"}]}"#,
    r#"{"name": "Sales Invoice", "module": "Test", "autoname": "Prompt", "is_submittable": 1, "fields": [
        {"fieldname": "company", "fieldtype": "Link", "options": "Company"},
        {"fieldname": "customer", "fieldtype": "Data"}, {"fieldname": "posting_date", "fieldtype": "Date"},
        {"fieldname": "due_date", "fieldtype": "Date"}, {"fieldname": "status", "fieldtype": "Data"},
        {"fieldname": "currency", "fieldtype": "Data"}, {"fieldname": "party_account_currency", "fieldtype": "Data"},
        {"fieldname": "is_pos", "fieldtype": "Check"}, {"fieldname": "disable_rounded_total", "fieldtype": "Check"},
        {"fieldname": "grand_total", "fieldtype": "Currency"}, {"fieldname": "rounded_total", "fieldtype": "Currency"},
        {"fieldname": "base_grand_total", "fieldtype": "Currency"},
        {"fieldname": "base_rounded_total", "fieldtype": "Currency"},
        {"fieldname": "outstanding_amount", "fieldtype": "Currency"},
        {"fieldname": "debit_to", "fieldtype": "Data"},
        {"fieldname": "payment_terms_template", "fieldtype": "Data"}]}"#,
    r#"{"name": "Sales Order", "module": "Test", "autoname": "Prompt", "is_submittable": 1, "fields": [
        {"fieldname": "company", "fieldtype": "Link", "options": "Company"},
        {"fieldname": "transaction_date", "fieldtype": "Date", "label": "Date"},
        {"fieldname": "currency", "fieldtype": "Data"}, {"fieldname": "conversion_rate", "fieldtype": "Float"},
        {"fieldname": "selling_price_list", "fieldtype": "Data"},
        {"fieldname": "price_list_currency", "fieldtype": "Data"},
        {"fieldname": "plc_conversion_rate", "fieldtype": "Float"},
        {"fieldname": "payment_terms_template", "fieldtype": "Data"}]}"#,
    r#"{"name": "Payment Schedule", "module": "Test", "istable": 1, "fields": [
        {"fieldname": "payment_term", "fieldtype": "Data"}, {"fieldname": "due_date", "fieldtype": "Date"},
        {"fieldname": "invoice_portion", "fieldtype": "Percent"},
        {"fieldname": "payment_amount", "fieldtype": "Currency"},
        {"fieldname": "base_payment_amount", "fieldtype": "Currency"},
        {"fieldname": "due_date_based_on", "fieldtype": "Data"}, {"fieldname": "credit_days", "fieldtype": "Int"},
        {"fieldname": "credit_months", "fieldtype": "Int"}, {"fieldname": "discount", "fieldtype": "Float"},
        {"fieldname": "discount_type", "fieldtype": "Data"}]}"#,
];

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    erp_party::register(&mut reg)?;
    reg.load_json(DOCTYPES)?;
    erp_transactions::register(&mut reg);
    Ok(reg)
}

fn row(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

fn date(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap_or_default()
}

fn message<T>(result: Result<T>) -> String {
    result.err().map(|e| e.to_string()).unwrap_or_default()
}

macro_rules! setup {
    ($ctx:ident) => {
        let reg = registry()?;
        let mut store = test_store(&reg)?;
        let mut $ctx = Ctx::new(&mut *store, &reg, "Administrator");
        $ctx.clock = || date(2026, 12, 23).and_hms_opt(8, 0, 0).unwrap_or_default();
        fixtures(&mut $ctx)?;
    };
}

fn fixtures(ctx: &mut Ctx<'_>) -> Result<()> {
    for currency in ["IDR", "USD", "EUR"] {
        ctx.store.insert(
            "Currency",
            row(json!({"name": currency, "currency_name": currency, "enabled": 1, "docstatus": 0})),
        )?;
    }
    ctx.store.insert(
        "Company",
        row(
            json!({"name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR",
            "default_receivable_account": "Piutang - C", "docstatus": 0}),
        ),
    )?;
    ctx.store.insert(
        "Account",
        row(
            json!({"name": "Piutang - C", "account_name": "Piutang", "company": "_C", "is_group": 0,
            "account_type": "Receivable", "account_currency": "IDR", "docstatus": 0, "lft": 0, "rgt": 0}),
        ),
    )?;
    ctx.store.insert(
        "Fiscal Year",
        row(
            json!({"name": "2026", "year_start_date": "2026-01-01", "year_end_date": "2026-12-31",
            "disabled": 0, "docstatus": 0}),
        ),
    )?;
    for (i, (from, to, day, rate, buying, selling)) in [
        ("USD", "IDR", "2026-12-01", 15000.0, 1, 1),
        ("USD", "IDR", "2026-12-20", 16000.0, 0, 1),
        ("USD", "IDR", "2026-12-20", 15900.0, 1, 0),
        ("IDR", "EUR", "2026-12-01", 0.00005, 1, 1),
    ]
    .into_iter()
    .enumerate()
    {
        ctx.store.insert(
            "Currency Exchange",
            row(
                json!({"name": format!("CE-{i}"), "date": day, "from_currency": from, "to_currency": to,
                "exchange_rate": rate, "for_buying": buying, "for_selling": selling, "docstatus": 0}),
            ),
        )?;
    }
    ctx.store.insert(
        "Payment Terms Template",
        row(json!({"name": "_T 30-70", "template_name": "_T 30-70", "docstatus": 0})),
    )?;
    for (i, (portion, days)) in [(30.0, 0), (70.0, 30)].into_iter().enumerate() {
        ctx.store.insert(
            "Payment Terms Template Detail",
            row(json!({"name": format!("_T-{i}"), "parent": "_T 30-70", "parenttype": "Payment Terms Template",
                "parentfield": "terms", "idx": i + 1, "invoice_portion": portion, "credit_days": days,
                "due_date_based_on": "Day(s) after invoice date", "docstatus": 0})),
        )?;
    }
    Ok(())
}

#[test]
fn exchange_rate_from_records() -> Result<()> {
    setup!(ctx);
    let on = date(2026, 12, 21);
    // catatan khusus sisi transaksi mengalahkan catatan dua sisi pada tanggal yang sama
    assert_eq!(
        get_exchange_rate(&mut ctx, "USD", "IDR", on, Side::Selling)?,
        16000.0
    );
    assert_eq!(
        get_exchange_rate(&mut ctx, "USD", "IDR", on, Side::Buying)?,
        15900.0
    );
    assert_eq!(
        get_exchange_rate(&mut ctx, "USD", "IDR", date(2026, 12, 10), Side::Any)?,
        15000.0
    );
    // kebalikan catatan arah lain
    assert_eq!(
        get_exchange_rate(&mut ctx, "EUR", "IDR", on, Side::Any)?,
        1.0 / 0.00005
    );
    assert_eq!(get_exchange_rate(&mut ctx, "IDR", "IDR", on, Side::Any)?, 1.0);
    assert_eq!(get_exchange_rate(&mut ctx, "USD", "EUR", on, Side::Any)?, 0.0);
    assert_eq!(
        message(get_exchange_rate(&mut ctx, "XXX", "IDR", on, Side::Any)),
        "Invalid currency: XXX"
    );
    // kurs basi diabaikan bila allow_stale dimatikan
    single::set_value(
        &mut ctx,
        "Accounts Settings",
        &[("allow_stale", json!(0)), ("stale_days", json!(5))],
    )?;
    assert_eq!(
        get_exchange_rate(&mut ctx, "USD", "IDR", date(2026, 12, 10), Side::Any)?,
        0.0
    );
    assert_eq!(
        get_exchange_rate(&mut ctx, "USD", "IDR", on, Side::Selling)?,
        16000.0
    );
    Ok(())
}

#[test]
fn price_list_currency_and_rates() -> Result<()> {
    setup!(ctx);
    ctx.store.insert(
        "Price List",
        row(
            json!({"name": "Jual USD", "price_list_name": "Jual USD", "currency": "USD", "selling": 1,
            "enabled": 1, "docstatus": 0}),
        ),
    )?;
    let mut doc =
        json!({"company": "_C", "transaction_date": "2026-12-21", "selling_price_list": "Jual USD"});
    set_price_list_currency(&mut ctx, "Sales Order", &mut doc, "IDR", Side::Selling)?;
    assert_eq!(doc["price_list_currency"], json!("USD"));
    assert_eq!(doc["plc_conversion_rate"].as_f64(), Some(16000.0));
    // mata uang dokumen kosong: ikut price list
    assert_eq!(doc["currency"], json!("USD"));
    assert_eq!(doc["conversion_rate"].as_f64(), Some(16000.0));
    validate_price_list(&mut ctx, "Sales Order", &doc, false)?;

    let mut doc = json!({"company": "_C", "transaction_date": "2026-12-21", "selling_price_list": "Jual USD",
        "currency": "IDR"});
    set_price_list_currency(&mut ctx, "Sales Order", &mut doc, "IDR", Side::Selling)?;
    assert_eq!(doc["conversion_rate"].as_f64(), Some(1.0));
    assert_eq!(doc["plc_conversion_rate"].as_f64(), Some(16000.0));

    store::set_value(ctx.store, "Price List", "Jual USD", &[("enabled", json!(0))])?;
    assert_eq!(
        message(validate_price_list(&mut ctx, "Sales Order", &doc, false)),
        "Price List Jual USD is disabled"
    );
    store::set_value(
        ctx.store,
        "Price List",
        "Jual USD",
        &[("enabled", json!(1)), ("selling", json!(0)), ("buying", json!(1))],
    )?;
    assert_eq!(
        message(validate_price_list(&mut ctx, "Sales Order", &doc, false)),
        "Price List Jual USD cannot be used on a selling transaction"
    );
    Ok(())
}

fn invoice(extra: Value) -> Value {
    let mut doc = json!({"company": "_C", "customer": "_Budi", "posting_date": "2026-12-23", "currency": "IDR",
        "party_account_currency": "IDR", "conversion_rate": 1, "grand_total": 1000, "base_grand_total": 1000,
        "rounded_total": 1000, "base_rounded_total": 1000, "debit_to": "Piutang - C",
        "items": [{"idx": 1, "item_code": "X", "qty": 1, "income_account": "Penjualan - C"}]});
    if let (Some(doc), Some(extra)) = (doc.as_object_mut(), extra.as_object()) {
        doc.extend(extra.clone());
    }
    doc
}

fn schedule(doc: &Value) -> Vec<(String, f64)> {
    doc["payment_schedule"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| {
            (
                r["due_date"].as_str().unwrap_or("").to_string(),
                r["payment_amount"].as_f64().unwrap_or(0.0),
            )
        })
        .collect()
}

#[test]
fn schedule_from_template_and_due_date() -> Result<()> {
    setup!(ctx);
    let mut doc = invoice(json!({"payment_terms_template": "_T 30-70"}));
    validate_all_documents_schedule(&mut ctx, "Sales Invoice", &mut doc)?;
    assert_eq!(
        schedule(&doc),
        vec![("2026-12-23".into(), 300.0), ("2027-01-22".into(), 700.0)]
    );
    // jatuh tempo dokumen diisi dari jadwal pada simpan berikutnya
    validate_all_documents_schedule(&mut ctx, "Sales Invoice", &mut doc)?;
    assert_eq!(doc["due_date"], json!("2027-01-22"));

    // tanpa template: satu baris penuh pada jatuh tempo dokumen
    let mut doc = invoice(json!({"due_date": "2027-01-05"}));
    validate_all_documents_schedule(&mut ctx, "Sales Invoice", &mut doc)?;
    assert_eq!(schedule(&doc), vec![("2027-01-05".into(), 1000.0)]);

    // jumlah jadwal manual harus sama dengan total
    let mut doc = invoice(json!({"due_date": "2027-01-05", "payment_schedule": [
        {"idx": 1, "due_date": "2027-01-05", "payment_amount": 400}]}));
    assert_eq!(
        message(validate_all_documents_schedule(
            &mut ctx,
            "Sales Invoice",
            &mut doc
        )),
        "Total Payment Amount in Payment Schedule must be equal to Grand / Rounded Total"
    );
    let mut doc = invoice(json!({"due_date": "2027-01-05", "payment_schedule": [
        {"idx": 1, "due_date": "2027-01-05", "payment_amount": 400},
        {"idx": 2, "due_date": "2027-01-05", "payment_amount": 600}]}));
    assert!(
        message(validate_all_documents_schedule(
            &mut ctx,
            "Sales Invoice",
            &mut doc
        ))
        .starts_with("Rows with duplicate due dates in other rows were found")
    );

    // jatuh tempo sebelum tanggal posting, atau melewati batas template
    let mut doc = invoice(json!({"due_date": "2026-12-01"}));
    assert_eq!(
        message(validate_all_documents_schedule(
            &mut ctx,
            "Sales Invoice",
            &mut doc
        )),
        "Due Date cannot be before Posting Date"
    );
    let mut doc = invoice(json!({"payment_terms_template": "_T 30-70", "payment_schedule": [
        {"idx": 1, "due_date": "2027-03-01", "invoice_portion": 100, "payment_amount": 1000}]}));
    assert_eq!(
        message(validate_all_documents_schedule(
            &mut ctx,
            "Sales Invoice",
            &mut doc
        )),
        "Due Date cannot be after 22-01-2027"
    );

    // POS dan retur tidak memakai jadwal
    let mut doc = invoice(json!({"is_pos": 1, "payment_terms_template": "_T 30-70"}));
    validate_all_documents_schedule(&mut ctx, "Sales Invoice", &mut doc)?;
    assert!(schedule(&doc).is_empty());
    assert_eq!(doc["payment_terms_template"], json!(""));
    Ok(())
}

#[test]
fn schedule_fetched_from_sales_order() -> Result<()> {
    setup!(ctx);
    single::set_value(
        &mut ctx,
        "Accounts Settings",
        &[("automatically_fetch_payment_terms", json!(1))],
    )?;
    ctx.store.insert(
        "Sales Order",
        row(json!({"name": "SO-1", "company": "_C", "payment_terms_template": "_T 30-70", "docstatus": 1})),
    )?;
    for (i, (portion, days, amount)) in [(40.0, 10, 4000.0), (60.0, 40, 6000.0)].into_iter().enumerate() {
        ctx.store.insert(
            "Payment Schedule",
            row(json!({"name": format!("PS-{i}"), "parent": "SO-1", "parenttype": "Sales Order",
                "parentfield": "payment_schedule", "idx": i + 1, "invoice_portion": portion,
                "due_date": "2026-11-01", "due_date_based_on": "Day(s) after invoice date", "credit_days": days,
                "payment_amount": amount, "docstatus": 1})),
        )?;
    }
    let mut doc = invoice(json!({"items": [
        {"idx": 1, "item_code": "X", "qty": 1, "sales_order": "SO-1"},
        {"idx": 2, "item_code": "Y", "qty": 1, "sales_order": "SO-1"}]}));
    validate_all_documents_schedule(&mut ctx, "Sales Invoice", &mut doc)?;
    assert_eq!(
        schedule(&doc),
        vec![("2027-01-02".into(), 400.0), ("2027-02-01".into(), 600.0)]
    );
    assert_eq!(doc["payment_terms_template"], json!("_T 30-70"));
    assert_eq!(doc["ignore_default_payment_terms_template"], json!(1));
    Ok(())
}

#[test]
fn qty_fiscal_year_and_party_checks() -> Result<()> {
    setup!(ctx);
    let doc = invoice(json!({"items": [{"idx": 1, "item_code": "X", "qty": 0}]}));
    assert_eq!(
        message(validate_qty_is_not_zero("Sales Invoice", &doc, false)),
        "Row #1: Quantity for Item X cannot be zero."
    );
    validate_qty_is_not_zero("Sales Invoice", &doc, true)?;

    let mut order = json!({"company": "_C", "transaction_date": "2027-01-05"});
    assert!(
        message(validate_date_with_fiscal_year(
            &mut ctx,
            "Sales Order",
            &mut order
        ))
        .contains("is not in any active Fiscal Year")
    );
    let mut order = json!({"company": "_C", "transaction_date": "2026-06-05"});
    validate_date_with_fiscal_year(&mut ctx, "Sales Order", &mut order)?;

    ctx.store.insert(
        "Customer",
        row(json!({"name": "_Budi", "customer_name": "_Budi", "disabled": 1, "docstatus": 0})),
    )?;
    assert_eq!(
        message(validate_party(
            &mut ctx,
            "Sales Invoice",
            &invoice(json!({})),
            "IDR"
        )),
        "Customer _Budi is disabled"
    );
    store::set_value(ctx.store, "Customer", "_Budi", &[("disabled", json!(0))])?;
    validate_party(&mut ctx, "Sales Invoice", &invoice(json!({})), "IDR")?;
    // akun piutang IDR tidak bisa dipakai untuk invoice USD
    assert_eq!(
        message(validate_party(
            &mut ctx,
            "Sales Invoice",
            &invoice(json!({"currency": "USD"})),
            "IDR"
        )),
        "Party Account Piutang - C currency (IDR) and document currency (USD) should be same"
    );
    let same_account = invoice(json!({"items": [{"idx": 1, "item_code": "X", "qty": 1,
        "income_account": "Piutang - C"}]}));
    assert_eq!(
        message(validate_party(&mut ctx, "Sales Invoice", &same_account, "IDR")),
        "Row 1: Income Account Piutang - C cannot be same as Debit To (Party Account) Piutang - C"
    );

    ctx.store.insert(
        "Supplier",
        row(
            json!({"name": "_Sup", "supplier_name": "_Sup", "on_hold": 1, "hold_type": "Invoices",
            "release_date": "2027-01-01", "docstatus": 0}),
        ),
    )?;
    let po = json!({"supplier": "_Sup"});
    assert_eq!(
        message(ensure_supplier_is_not_blocked(&mut ctx, "Purchase Order", &po)),
        "_Sup is blocked so this transaction cannot proceed"
    );
    // hold "Invoices" tidak menahan penerimaan barang; tanggal rilis lewat membuka tahanan
    ensure_supplier_is_not_blocked(&mut ctx, "Purchase Receipt", &po)?;
    store::set_value(
        ctx.store,
        "Supplier",
        "_Sup",
        &[("release_date", json!("2026-12-01"))],
    )?;
    ensure_supplier_is_not_blocked(&mut ctx, "Purchase Order", &po)?;
    Ok(())
}

#[test]
fn update_invoice_status_marks_overdue() -> Result<()> {
    setup!(ctx);
    let invoices = [
        (
            "SI-A",
            "Unpaid",
            1000,
            0,
            "2026-12-20",
            vec![("2026-12-20", 1000)],
        ),
        (
            "SI-B",
            "Partly Paid",
            600,
            0,
            "2027-01-20",
            vec![("2026-12-01", 400), ("2027-01-20", 600)],
        ),
        (
            "SI-C",
            "Unpaid and Discounted",
            1000,
            0,
            "2026-12-01",
            vec![("2026-12-01", 1000)],
        ),
        ("SI-D", "Unpaid", 1000, 1, "2026-12-01", vec![]),
        ("SI-E", "Paid", 0, 0, "2026-12-01", vec![("2026-12-01", 1000)]),
        (
            "SI-F",
            "Unpaid",
            1000,
            0,
            "2026-12-23",
            vec![("2026-12-23", 1000)],
        ),
    ];
    for (name, status, outstanding, pos, due, terms) in &invoices {
        ctx.store.insert(
            "Sales Invoice",
            row(json!({"name": name, "status": status, "docstatus": 1, "outstanding_amount": outstanding,
                "grand_total": 1000, "rounded_total": 1000, "base_grand_total": 1000, "base_rounded_total": 1000,
                "currency": "IDR", "party_account_currency": "IDR", "is_pos": pos, "due_date": due})),
        )?;
        for (i, (day, amount)) in terms.iter().enumerate() {
            ctx.store.insert(
                "Payment Schedule",
                row(
                    json!({"name": format!("{name}-{i}"), "parent": name, "parenttype": "Sales Invoice",
                    "parentfield": "payment_schedule", "idx": i + 1, "due_date": day,
                    "payment_amount": amount, "base_payment_amount": amount, "docstatus": 1}),
                ),
            )?;
        }
    }
    update_invoice_status(&mut ctx)?;
    let status = |ctx: &mut Ctx<'_>, name: &str| -> Result<String> {
        Ok(store::get(ctx.store, "Sales Invoice", name)?
            .and_then(|r| r.get("status").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_default())
    };
    assert_eq!(status(&mut ctx, "SI-A")?, "Overdue");
    assert_eq!(status(&mut ctx, "SI-B")?, "Partly Paid");
    assert_eq!(status(&mut ctx, "SI-C")?, "Overdue and Discounted");
    assert_eq!(status(&mut ctx, "SI-D")?, "Overdue");
    assert_eq!(status(&mut ctx, "SI-E")?, "Paid");
    assert_eq!(status(&mut ctx, "SI-F")?, "Unpaid");
    // diulang: tidak ada status yang berubah lagi
    update_invoice_status(&mut ctx)?;
    assert_eq!(status(&mut ctx, "SI-A")?, "Overdue");
    assert_eq!(status(&mut ctx, "SI-B")?, "Partly Paid");
    assert_eq!(status(&mut ctx, "SI-C")?, "Overdue and Discounted");
    assert_eq!(status(&mut ctx, "SI-F")?, "Unpaid");
    assert!(reg_has_job(&registry()?), "job update_invoice_status terdaftar");
    // tanpa DocType invoice job tidak diambil alih dari Python
    let mut bare = Registry::default();
    bare.load_json(CORE_DOCTYPE_JSON)?;
    erp_transactions::register(&mut bare);
    assert!(!reg_has_job(&bare));
    Ok(())
}

fn reg_has_job(reg: &Registry) -> bool {
    reg.scheduled_jobs()
        .iter()
        .any(|j| j.method == erp_transactions::accounts_controller::UPDATE_INVOICE_STATUS_JOB)
}
