//! Sales Invoice -> General Ledger -> Payment Entry -> outstanding dan status.

use erp_accounts::{PaymentEntry, PurchaseInvoice, SalesInvoice};
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, document, test_store};

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_accounts::register(&mut reg)?;
    // child table invoice yang berada di crate lain
    reg.load_json(erp_party::DOCTYPE_JSON)?
        .load_json(erp_stock::DOCTYPE_JSON)?;
    Ok(reg)
}

fn row(v: Value) -> Result<Row> {
    Ok(serde_json::from_value(v)?)
}

fn fixtures(ctx: &mut Ctx<'_>) -> Result<()> {
    let company = json!({"name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR",
        "default_receivable_account": "Piutang - C", "default_income_account": "Penjualan - C",
        "default_payable_account": "Hutang - C", "default_expense_account": "Beban - C",
        "cost_center": "Utama - C", "round_off_account": "Pembulatan - C",
        "round_off_cost_center": "Utama - C", "docstatus": 0});
    ctx.store.insert("Company", row(company)?)?;
    ctx.store.insert(
        "Fiscal Year",
        row(
            json!({"name": "2026", "year_start_date": "2026-01-01", "year_end_date": "2026-12-31",
            "disabled": 0, "docstatus": 0}),
        )?,
    )?;
    for (name, kind, report) in [
        ("Piutang", "Receivable", "Balance Sheet"),
        ("Kas", "Cash", "Balance Sheet"),
        ("PPN Keluaran", "Tax", "Balance Sheet"),
        ("Penjualan", "Income Account", "Profit and Loss"),
        ("Pembulatan", "Round Off", "Profit and Loss"),
        ("Hutang", "Payable", "Balance Sheet"),
        ("PPN Masukan", "Tax", "Balance Sheet"),
        ("PPh", "Tax", "Balance Sheet"),
        ("Beban", "Expense Account", "Profit and Loss"),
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
        $ctx.flags.ignore_links = true; // Customer, Item, Currency tidak dibuat
    };
}

fn invoice(items: Value) -> Result<SalesInvoice> {
    Ok(serde_json::from_value(
        json!({"company": "_C", "customer": "Budi", "naming_series": "ACC-SINV-.YYYY.-",
        "due_date": "2026-12-31", "selling_price_list": "Standard Selling", "items": items,
        "taxes": [{"charge_type": "On Net Total", "account_head": "PPN Keluaran - C", "description": "PPN 11%",
            "rate": 11}]}),
    )?)
}

fn payment(invoice: &str, amount: i64) -> Result<PaymentEntry> {
    Ok(serde_json::from_value(
        json!({"payment_type": "Receive", "company": "_C", "party_type": "Customer",
        "party": "Budi", "naming_series": "ACC-PAY-.YYYY.-", "paid_from": "Piutang - C", "paid_to": "Kas - C",
        "paid_amount": amount, "references": [{"reference_doctype": "Sales Invoice",
        "reference_name": invoice, "allocated_amount": amount}]}),
    )?)
}

fn dec(v: &str) -> Decimal {
    v.parse().expect("angka")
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

fn state(ctx: &mut Ctx<'_>, name: &str) -> Result<(Decimal, String)> {
    let si: SalesInvoice = document::get(ctx, name)?;
    Ok((si.outstanding_amount.normalize(), si.status.unwrap_or_default()))
}

fn message<T: std::fmt::Debug>(r: Result<T>) -> String {
    match r {
        Err(e) => e.to_string(),
        Ok(v) => panic!("expected error, got {v:?}"),
    }
}

#[test]
fn invoice_then_payments() -> Result<()> {
    setup!(ctx);
    let mut si =
        invoice(json!([{"item_code": "", "item_name": "Jasa", "uom": "Nos", "qty": 2, "rate": 100_000.55}]))?;
    document::insert(&mut ctx, &mut si)?;
    assert_eq!(si.base.name, "ACC-SINV-2026-00001");
    assert_eq!(si.net_total.normalize(), dec("200001.1"));
    assert_eq!(si.total_taxes_and_charges.normalize(), dec("22000.12"));
    assert_eq!(si.grand_total.normalize(), dec("222001.22"));
    assert_eq!(si.rounded_total.normalize(), dec("222001"));
    assert_eq!(si.rounding_adjustment.normalize(), dec("-0.22"));
    assert_eq!(si.status.as_deref(), Some("Draft"));
    assert_eq!(si.against_income_account.as_deref(), Some("Penjualan - C"));

    document::submit(&mut ctx, &mut si)?;
    assert_eq!(balance(&mut ctx, "Piutang - C")?, dec("222001"));
    assert_eq!(balance(&mut ctx, "Penjualan - C")?, dec("-200001.1"));
    assert_eq!(balance(&mut ctx, "PPN Keluaran - C")?, dec("-22000.12"));
    assert_eq!(balance(&mut ctx, "Pembulatan - C")?, dec("0.22"));
    assert_eq!(state(&mut ctx, &si.base.name)?, (dec("222001"), "Unpaid".into()));

    let too_much = document::insert(&mut ctx, &mut payment(&si.base.name, 300_000)?);
    assert_eq!(
        message(too_much),
        "Row #1: Allocated Amount cannot be greater than outstanding amount."
    );
    let mut first = payment(&si.base.name, 100_000)?;
    document::insert(&mut ctx, &mut first)?;
    document::submit(&mut ctx, &mut first)?;
    assert_eq!(
        state(&mut ctx, &si.base.name)?,
        (dec("122001"), "Partly Paid".into())
    );
    let mut second = payment(&si.base.name, 122_001)?;
    document::insert(&mut ctx, &mut second)?;
    document::submit(&mut ctx, &mut second)?;
    assert_eq!(state(&mut ctx, &si.base.name)?, (dec("0"), "Paid".into()));
    assert_eq!(balance(&mut ctx, "Piutang - C")?, dec("0"));
    assert_eq!(balance(&mut ctx, "Kas - C")?, dec("222001"));

    // invoice yang sudah dibayar tidak bisa dibatalkan sebelum pembayarannya
    ctx.flags.ignore_links = false; // flag ini juga mematikan cek back-link
    let mut current: SalesInvoice = document::get(&mut ctx, &si.base.name)?;
    let blocked = message(document::cancel(&mut ctx, &mut current));
    assert!(blocked.contains("is linked with Payment Entry"), "{blocked}");
    // pembatalan yang ditolak tidak meninggalkan entri pembalik
    let filters = [
        ("voucher_no", Value::from(si.base.name.as_str())),
        ("is_cancelled", Value::from(1)),
    ];
    assert!(ctx.store.find("GL Entry", &filters)?.is_empty());
    ctx.flags.ignore_links = true;

    for name in [&second.base.name, &first.base.name] {
        let mut pe: PaymentEntry = document::get(&mut ctx, name)?;
        document::cancel(&mut ctx, &mut pe)?;
    }
    assert_eq!(state(&mut ctx, &si.base.name)?, (dec("222001"), "Unpaid".into()));
    assert_eq!(balance(&mut ctx, "Kas - C")?, dec("0"));
    let mut current: SalesInvoice = document::get(&mut ctx, &si.base.name)?;
    document::cancel(&mut ctx, &mut current)?;
    for account in [
        "Piutang - C",
        "Penjualan - C",
        "PPN Keluaran - C",
        "Pembulatan - C",
    ] {
        assert_eq!(balance(&mut ctx, account)?, Decimal::ZERO, "{account}");
    }
    Ok(())
}

/// Invoice USD di akun piutang IDR: status dibandingkan dengan total dalam mata uang akun pihak.
#[test]
fn foreign_invoice_on_local_receivable() -> Result<()> {
    setup!(ctx);
    let mut si = invoice(json!([{"item_name": "Jasa", "uom": "Nos", "qty": 1, "rate": 100}]))?;
    si.currency = Some("USD".into());
    si.conversion_rate = dec("15000");
    si.taxes.clear();
    document::insert(&mut ctx, &mut si)?;
    document::submit(&mut ctx, &mut si)?;
    assert_eq!(state(&mut ctx, &si.base.name)?, (dec("1500000"), "Unpaid".into()));
    let mut pe = payment(&si.base.name, 750_000)?;
    document::insert(&mut ctx, &mut pe)?;
    document::submit(&mut ctx, &mut pe)?;
    assert_eq!(
        state(&mut ctx, &si.base.name)?,
        (dec("750000"), "Partly Paid".into())
    );

    let mut je: erp_accounts::JournalEntry = serde_json::from_value(json!({"voucher_type": "Journal Entry",
        "company": "_C", "naming_series": "ACC-JV-.YYYY.-", "posting_date": "2026-12-22",
        "accounts": [{"account": "Kas - C", "debit_in_account_currency": 1},
            {"account": "Piutang - C", "party_type": "Customer", "party": "Budi", "credit_in_account_currency": 1,
             "reference_type": "Sales Invoice", "reference_name": si.base.name}]}))?;
    assert_eq!(
        message(document::insert(&mut ctx, &mut je)),
        "Reference Type Sales Invoice is not supported yet for Journal Entry"
    );
    Ok(())
}

#[test]
fn unsupported_and_invalid() -> Result<()> {
    setup!(ctx);
    let item = json!({"item_name": "Jasa", "uom": "Nos", "qty": 1, "rate": 10});
    let mut stock = invoice(json!([item]))?;
    stock.update_stock = true;
    assert_eq!(
        message(document::insert(&mut ctx, &mut stock)),
        "Update Stock is not supported yet for Sales Invoice"
    );
    let mut wrong = invoice(json!([item]))?;
    wrong.debit_to = Some("Kas - C".into());
    assert_eq!(
        message(document::insert(&mut ctx, &mut wrong)),
        "Please ensure Debit To account is a Receivable account."
    );
    let mut linked = invoice(json!([item]))?;
    linked.items[0].delivery_note = Some("MAT-DN-1".into());
    assert_eq!(
        message(document::insert(&mut ctx, &mut linked)),
        "Row #1: delivery_note and dn_detail must be set together"
    );
    let mut template = invoice(json!([item]))?;
    template.items[0].item_tax_template = Some("PPN - C".into());
    assert!(message(document::insert(&mut ctx, &mut template)).starts_with("Item Tax Template without"));
    let mut zero = invoice(json!([{"item_name": "Jasa", "uom": "Nos", "qty": 0, "rate": 10}]))?;
    assert_eq!(
        message(document::insert(&mut ctx, &mut zero)),
        "Row #1: Quantity cannot be zero"
    );
    Ok(())
}

#[test]
fn purchase_invoice_then_payment() -> Result<()> {
    setup!(ctx);
    let mut pi: PurchaseInvoice = serde_json::from_value(json!({"company": "_C", "supplier": "PT Sumber",
        "naming_series": "ACC-PINV-.YYYY.-", "buying_price_list": "Standard Buying", "bill_no": "F-1",
        "items": [{"item_name": "Jasa", "uom": "Nos", "qty": 3, "rate": 100_000}],
        "taxes": [
            {"charge_type": "On Net Total", "account_head": "PPN Masukan - C", "description": "PPN", "rate": 11,
                "category": "Total", "add_deduct_tax": "Add"},
            {"charge_type": "On Net Total", "account_head": "PPh - C", "description": "PPh 23", "rate": 2,
                "category": "Total", "add_deduct_tax": "Deduct"}]}))?;
    document::insert(&mut ctx, &mut pi)?;
    assert_eq!(pi.grand_total.normalize(), dec("327000"));
    assert_eq!(pi.taxes_and_charges_added.normalize(), dec("33000"));
    assert_eq!(pi.taxes_and_charges_deducted.normalize(), dec("6000"));
    document::submit(&mut ctx, &mut pi)?;
    assert_eq!(balance(&mut ctx, "Hutang - C")?, dec("-327000"));
    assert_eq!(balance(&mut ctx, "Beban - C")?, dec("300000"));
    assert_eq!(balance(&mut ctx, "PPN Masukan - C")?, dec("33000"));
    assert_eq!(balance(&mut ctx, "PPh - C")?, dec("-6000"));
    let saved: PurchaseInvoice = document::get(&mut ctx, &pi.base.name)?;
    assert_eq!(
        (saved.outstanding_amount.normalize(), saved.status.as_deref()),
        (dec("327000"), Some("Unpaid"))
    );

    let mut pe: PaymentEntry = serde_json::from_value(json!({"payment_type": "Pay", "company": "_C",
        "party_type": "Supplier", "party": "PT Sumber", "naming_series": "ACC-PAY-.YYYY.-",
        "paid_from": "Kas - C", "paid_to": "Hutang - C", "paid_amount": 400_000,
        "references": [{"reference_doctype": "Purchase Invoice", "reference_name": pi.base.name,
            "allocated_amount": 327_000}]}))?;
    document::insert(&mut ctx, &mut pe)?;
    assert_eq!(pe.unallocated_amount.normalize(), dec("73000"));
    document::submit(&mut ctx, &mut pe)?;
    assert_eq!(balance(&mut ctx, "Kas - C")?, dec("-400000"));
    // sisa 73.000 menjadi uang muka di akun hutang
    assert_eq!(balance(&mut ctx, "Hutang - C")?, dec("73000"));
    let saved: PurchaseInvoice = document::get(&mut ctx, &pi.base.name)?;
    assert_eq!(
        (saved.outstanding_amount.normalize(), saved.status.as_deref()),
        (dec("0"), Some("Paid"))
    );
    document::cancel(&mut ctx, &mut pe)?;
    let saved: PurchaseInvoice = document::get(&mut ctx, &pi.base.name)?;
    assert_eq!(saved.outstanding_amount.normalize(), dec("327000"));
    let mut current = saved;
    document::cancel(&mut ctx, &mut current)?;
    for account in ["Hutang - C", "Beban - C", "PPN Masukan - C", "PPh - C", "Kas - C"] {
        assert_eq!(balance(&mut ctx, account)?, Decimal::ZERO, "{account}");
    }
    Ok(())
}
