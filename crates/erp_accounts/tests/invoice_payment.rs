//! Sales Invoice -> General Ledger -> Payment Entry -> outstanding dan status.

use erp_accounts::{PaymentEntry, PurchaseInvoice, SalesInvoice};
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, document, single, test_store};

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_accounts::register(&mut reg)?;
    // child table invoice yang berada di crate lain
    reg.load_json(erp_party::DOCTYPE_JSON)?
        .load_json(erp_stock::DOCTYPE_JSON)?
        .load_json(erp_stock_core::DOCTYPE_JSON)?;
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
    for (name, side) in [("Standard Selling", "selling"), ("Standard Buying", "buying")] {
        ctx.store.insert(
            "Price List",
            row(
                json!({"name": name, "price_list_name": name, "enabled": 1, side: 1, "currency": "IDR",
                "docstatus": 0}),
            )?,
        )?;
    }
    ctx.store.insert(
        "Customer",
        row(json!({"name": "Budi", "customer_name": "Budi", "docstatus": 0}))?,
    )?;
    ctx.store.insert(
        "Supplier",
        row(json!({"name": "PT Sumber", "supplier_name": "PT Sumber", "docstatus": 0}))?,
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
    single::set_value(
        &mut ctx,
        "Accounts Settings",
        &[(
            "allow_multi_currency_invoices_against_single_party_account",
            json!(1),
        )],
    )?;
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
    // Journal Entry terhadap invoice mengurangi outstanding, dan batalnya mengembalikan
    document::insert(&mut ctx, &mut je)?;
    document::submit(&mut ctx, &mut je)?;
    assert_eq!(state(&mut ctx, &si.base.name)?.0, dec("749999"));
    let mut over: erp_accounts::JournalEntry =
        serde_json::from_value(json!({"voucher_type": "Journal Entry",
        "company": "_C", "naming_series": "ACC-JV-.YYYY.-", "posting_date": "2026-12-22",
        "accounts": [{"account": "Kas - C", "debit_in_account_currency": 800_000},
            {"account": "Piutang - C", "party_type": "Customer", "party": "Budi",
             "credit_in_account_currency": 800_000,
             "reference_type": "Sales Invoice", "reference_name": si.base.name}]}))?;
    assert_eq!(
        message(document::insert(&mut ctx, &mut over)),
        format!(
            "Payment against Sales Invoice {} cannot be greater than Outstanding Amount 749999",
            si.base.name
        )
    );
    document::cancel(&mut ctx, &mut je)?;
    assert_eq!(state(&mut ctx, &si.base.name)?.0, dec("750000"));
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

/// Harga dari Item Price, diskon dari Pricing Rule, dan jadwal pembayaran dari termin Customer lewat
/// `set_missing_values` dan `AccountsController.validate`.
#[test]
fn invoice_uses_shared_transaction_controller() -> Result<()> {
    setup!(ctx);
    for (doctype, value) in [
        (
            "Item",
            json!({"name": "SVC", "item_code": "SVC", "item_name": "Jasa Servis", "item_group": "Jasa",
                "is_stock_item": 0,
                "is_sales_item": 1, "stock_uom": "Nos"}),
        ),
        (
            "Item Price",
            json!({"name": "IP-SVC", "item_code": "SVC", "price_list": "Standard Selling",
                "price_list_rate": 50_000, "selling": 1, "currency": "IDR"}),
        ),
        (
            "Pricing Rule",
            json!({"name": "PR-10", "title": "PR-10", "apply_on": "Item Code", "selling": 1, "buying": 0,
                "disable": 0, "price_or_product_discount": "Price", "rate_or_discount": "Discount Percentage",
                "discount_percentage": 10, "currency": "IDR", "company": "_C"}),
        ),
        (
            "Pricing Rule Item Code",
            json!({"name": "PR-10-1", "parent": "PR-10", "parenttype": "Pricing Rule", "parentfield": "items",
                "idx": 1, "item_code": "SVC"}),
        ),
        (
            "Payment Terms Template",
            json!({"name": "30-70", "template_name": "30-70"}),
        ),
        (
            "Payment Terms Template Detail",
            json!({"name": "T1", "parent": "30-70", "parenttype": "Payment Terms Template",
                "parentfield": "terms", "idx": 1, "invoice_portion": 30,
                "due_date_based_on": "Day(s) after invoice date", "credit_days": 0}),
        ),
        (
            "Payment Terms Template Detail",
            json!({"name": "T2", "parent": "30-70", "parenttype": "Payment Terms Template",
                "parentfield": "terms", "idx": 2, "invoice_portion": 70,
                "due_date_based_on": "Day(s) after invoice date", "credit_days": 30}),
        ),
        (
            "Customer",
            json!({"name": "Tempo", "customer_name": "PT Tempo", "payment_terms": "30-70"}),
        ),
    ] {
        let mut value = row(value)?;
        value.insert("docstatus".into(), Value::from(0));
        ctx.store.insert(doctype, value)?;
    }
    let mut si: SalesInvoice = serde_json::from_value(json!({"company": "_C", "customer": "Tempo",
        "naming_series": "ACC-SINV-.YYYY.-", "selling_price_list": "Standard Selling",
        "items": [{"item_code": "SVC", "qty": 10}]}))?;
    document::insert(&mut ctx, &mut si)?;
    assert_eq!(si.customer_name.as_deref(), Some("PT Tempo"));
    assert_eq!(si.debit_to.as_deref(), Some("Piutang - C"));
    let item = &si.items[0];
    assert_eq!(
        (
            item.price_list_rate.normalize(),
            item.discount_percentage.normalize(),
            item.rate.normalize(),
        ),
        (Decimal::from(50_000), Decimal::from(10), Decimal::from(45_000))
    );
    assert_eq!(si.grand_total.normalize(), Decimal::from(450_000));
    let schedule: Vec<(Option<NaiveDate>, Decimal)> = si
        .payment_schedule
        .iter()
        .map(|r| (r.due_date, r.payment_amount.normalize()))
        .collect();
    assert_eq!(
        schedule,
        vec![
            (NaiveDate::from_ymd_opt(2026, 12, 22), Decimal::from(135_000)),
            (NaiveDate::from_ymd_opt(2027, 1, 21), Decimal::from(315_000)),
        ]
    );
    assert_eq!(si.due_date, NaiveDate::from_ymd_opt(2027, 1, 21));
    Ok(())
}

/// Alokasi per termin, baris deductions (biaya bank), dan selisih yang belum nol menolak submit.
#[test]
fn payment_by_term_with_deductions() -> Result<()> {
    setup!(ctx);
    for (doctype, value) in [
        (
            "Payment Terms Template",
            json!({"name": "30-70", "template_name": "30-70"}),
        ),
        (
            "Payment Terms Template Detail",
            json!({"name": "T1", "parent": "30-70", "parenttype": "Payment Terms Template",
                "parentfield": "terms", "idx": 1, "payment_term": "Muka", "invoice_portion": 30,
                "due_date_based_on": "Day(s) after invoice date", "credit_days": 0}),
        ),
        (
            "Payment Terms Template Detail",
            json!({"name": "T2", "parent": "30-70", "parenttype": "Payment Terms Template",
                "parentfield": "terms", "idx": 2, "payment_term": "Pelunasan", "invoice_portion": 70,
                "due_date_based_on": "Day(s) after invoice date", "credit_days": 30}),
        ),
    ] {
        let mut value = row(value)?;
        value.insert("docstatus".into(), Value::from(0));
        ctx.store.insert(doctype, value)?;
    }
    let mut si: SalesInvoice = serde_json::from_value(json!({"company": "_C", "customer": "Budi",
        "naming_series": "ACC-SINV-.YYYY.-", "payment_terms_template": "30-70",
        "selling_price_list": "Standard Selling",
        "items": [{"item_name": "Jasa", "uom": "Nos", "qty": 1, "rate": 100_000}]}))?;
    document::insert(&mut ctx, &mut si)?;
    document::submit(&mut ctx, &mut si)?;

    let pay = |paid: i64, term: &str, allocated: i64, deductions: Value| -> Result<PaymentEntry> {
        Ok(serde_json::from_value(
            json!({"payment_type": "Receive", "company": "_C", "party_type": "Customer", "party": "Budi",
            "naming_series": "ACC-PAY-.YYYY.-", "paid_to": "Kas - C", "paid_amount": paid,
            "deductions": deductions, "references": [{"reference_doctype": "Sales Invoice",
            "reference_name": si.base.name, "payment_term": term, "allocated_amount": allocated}]}),
        )?)
    };
    // termin tidak boleh dibayar melebihi sisanya
    let mut over = pay(31_000, "Muka", 31_000, json!([]))?;
    assert!(message(document::insert(&mut ctx, &mut over)).contains("Payment Term Muka"));
    let mut short = pay(29_000, "Muka", 30_000, json!([]))?;
    document::insert(&mut ctx, &mut short)?;
    assert_eq!(short.difference_amount.normalize(), Decimal::from(1000));
    assert!(message(document::submit(&mut ctx, &mut short)).starts_with("Difference Amount is 1000."));

    let mut pe = pay(
        29_000,
        "Muka",
        30_000,
        json!([{"account": "Beban - C", "amount": 1000}]),
    )?;
    document::insert(&mut ctx, &mut pe)?;
    // akun pihak diisi dari Customer/Company
    assert_eq!(pe.paid_from.as_deref(), Some("Piutang - C"));
    assert_eq!(pe.party_name.as_deref(), Some("Budi"));
    assert_eq!(
        (
            pe.difference_amount.normalize(),
            pe.unallocated_amount.normalize()
        ),
        (Decimal::ZERO, Decimal::ZERO)
    );
    document::submit(&mut ctx, &mut pe)?;
    assert_eq!(
        state(&mut ctx, &si.base.name)?,
        (Decimal::from(70_000), "Partly Paid".into())
    );
    assert_eq!(terms(&mut ctx, &si.base.name)?, vec![(30_000, 0), (0, 70_000)]);
    let charges: Decimal = ctx
        .store
        .find("GL Entry", &[("account", Value::from("Beban - C"))])?
        .iter()
        .map(|r| number(r, "debit") - number(r, "credit"))
        .sum();
    assert_eq!(charges.normalize(), Decimal::from(1000));

    document::cancel(&mut ctx, &mut pe)?;
    assert_eq!(terms(&mut ctx, &si.base.name)?, vec![(0, 30_000), (0, 70_000)]);
    assert_eq!(state(&mut ctx, &si.base.name)?.0, Decimal::from(100_000));
    Ok(())
}

/// (paid_amount, outstanding) jadwal pembayaran Sales Invoice, urut `idx`.
fn terms(ctx: &mut Ctx<'_>, invoice: &str) -> Result<Vec<(i64, i64)>> {
    let si: SalesInvoice = document::get(ctx, invoice)?;
    let whole = |d: Decimal| d.normalize().to_string().parse().unwrap_or(-1);
    Ok(si
        .payment_schedule
        .iter()
        .map(|r| (whole(r.paid_amount), whole(r.outstanding)))
        .collect())
}

/// Payment Request atas invoice: status dan sisa mengikuti Payment Entry yang dibuat darinya.
#[test]
fn payment_request_follows_payment_entry() -> Result<()> {
    setup!(ctx);
    let bank = json!({"name": "BCA - C", "account_name": "BCA", "company": "_C", "account": "Kas - C",
        "is_company_account": 1, "is_default": 1, "disabled": 0, "docstatus": 0});
    ctx.store.insert("Bank Account", row(bank)?)?;
    let mut si = invoice(json!([{"item_name": "Jasa", "uom": "Nos", "qty": 1, "rate": 100_000}]))?;
    document::insert(&mut ctx, &mut si)?;
    document::submit(&mut ctx, &mut si)?;

    let args = row(json!({"dt": "Sales Invoice", "dn": si.base.name, "submit_doc": 1}))?;
    let request = erp_accounts::payment_request::make_payment_request(&mut ctx, &args)?;
    assert_eq!(request.status.as_deref(), Some("Requested"));
    assert_eq!(request.outstanding_amount.normalize(), dec("111000"));
    assert_eq!(request.bank_account.as_deref(), Some("BCA - C"));
    let again = erp_accounts::payment_request::make_payment_request(&mut ctx, &args);
    assert_eq!(message(again), "Payment Request is already created");

    let mut entry = request.payment_entry(&mut ctx)?;
    assert_eq!(entry.paid_to.as_deref(), Some("Kas - C"));
    assert_eq!(entry.paid_amount.normalize(), dec("111000"));
    assert_eq!(
        entry.references[0].payment_request.as_deref(),
        Some(request.base.name.as_str())
    );
    document::insert(&mut ctx, &mut entry)?;
    document::submit(&mut ctx, &mut entry)?;
    assert_eq!(state(&mut ctx, &si.base.name)?, (dec("0"), "Paid".into()));
    let paid: erp_accounts::PaymentRequest = document::get(&mut ctx, &request.base.name)?;
    assert_eq!(
        (paid.status.as_deref(), paid.outstanding_amount.normalize()),
        (Some("Paid"), dec("0"))
    );

    document::cancel(&mut ctx, &mut entry)?;
    let reopened: erp_accounts::PaymentRequest = document::get(&mut ctx, &request.base.name)?;
    assert_eq!(
        (
            reopened.status.as_deref(),
            reopened.outstanding_amount.normalize()
        ),
        (Some("Requested"), dec("111000"))
    );
    Ok(())
}

/// Poin diperoleh dari invoice, ditukar di invoice berikutnya, dan dikembalikan saat dibatalkan.
#[test]
fn loyalty_points_earned_and_redeemed() -> Result<()> {
    setup!(ctx);
    for (doctype, value) in [
        (
            "Loyalty Program",
            json!({"name": "Setia", "loyalty_program_name": "Setia", "company": "_C",
                "from_date": "2026-01-01", "conversion_factor": 100, "expiry_duration": 30,
                "expense_account": "Beban - C", "cost_center": "Utama - C"}),
        ),
        (
            "Loyalty Program Collection",
            json!({"name": "R1", "parent": "Setia", "parenttype": "Loyalty Program",
                "parentfield": "collection_rules", "idx": 1, "tier_name": "Perunggu", "min_spent": 0,
                "collection_factor": 1000}),
        ),
    ] {
        let mut value = row(value)?;
        value.insert("docstatus".into(), Value::from(0));
        ctx.store.insert(doctype, value)?;
    }
    let item = json!([{"item_name": "Jasa", "uom": "Nos", "qty": 1, "rate": 100_000}]);
    let mut first = invoice(item.clone())?;
    first.loyalty_program = Some("Setia".into());
    document::insert(&mut ctx, &mut first)?;
    document::submit(&mut ctx, &mut first)?;
    assert_eq!(points(&mut ctx)?, 111);

    let mut second = invoice(item)?;
    second.loyalty_program = Some("Setia".into());
    second.redeem_loyalty_points = true;
    second.loyalty_points = 200;
    let refused = message(document::insert(&mut ctx, &mut second));
    assert_eq!(refused, "You don't have enough Loyalty Points to redeem");
    second.loyalty_points = 50;
    document::insert(&mut ctx, &mut second)?;
    assert_eq!(second.loyalty_amount.normalize(), dec("5000"));
    assert_eq!(second.outstanding_amount.normalize(), dec("106000"));
    document::submit(&mut ctx, &mut second)?;
    assert_eq!(balance(&mut ctx, "Beban - C")?, dec("5000"));
    assert_eq!(balance(&mut ctx, "Piutang - C")?, dec("217000"));
    assert_eq!(
        state(&mut ctx, &second.base.name)?,
        (dec("106000"), "Partly Paid".into())
    );
    assert_eq!(points(&mut ctx)?, 167);

    let blocked = message(document::cancel(&mut ctx, &mut first));
    assert!(blocked.contains("has been redeemed"), "{blocked}");
    document::cancel(&mut ctx, &mut second)?;
    assert_eq!(points(&mut ctx)?, 111);
    assert_eq!(balance(&mut ctx, "Beban - C")?, dec("0"));
    Ok(())
}

/// Saldo poin semua entri.
fn points(ctx: &mut Ctx<'_>) -> Result<i64> {
    Ok(ctx
        .store
        .find("Loyalty Point Entry", &[])?
        .iter()
        .map(|r| {
            r.get("loyalty_points")
                .map_or(0, |v| frappe_core::num::cint(v, 0))
        })
        .sum())
}

/// Subscription bulanan yang mulai dua bulan lalu ditagih sampai hari ini, lalu dibatalkan dan dimulai ulang.
#[test]
fn subscription_bills_elapsed_periods() -> Result<()> {
    setup!(ctx);
    for (doctype, value) in [
        (
            "Item",
            json!({"name": "Langganan", "item_code": "Langganan", "item_name": "Langganan", "stock_uom": "Nos",
                "item_group": "Jasa"}),
        ),
        (
            "Subscription Plan",
            json!({"name": "Bulanan", "plan_name": "Bulanan", "currency": "IDR", "item": "Langganan",
                "price_determination": "Fixed Rate", "cost": 100_000, "billing_interval": "Month",
                "billing_interval_count": 1}),
        ),
    ] {
        let mut value = row(value)?;
        value.insert("docstatus".into(), Value::from(0));
        ctx.store.insert(doctype, value)?;
    }
    let mut subscription: erp_accounts::subscription::Billing = serde_json::from_value(json!({
        "company": "_C", "party_type": "Customer", "party": "Budi", "start_date": "2026-10-22",
        "generate_new_invoices_past_due_date": 1, "submit_invoice": 1,
        "generate_invoice_at": "Postpaid (bill at period end)", "plans": [{"plan": "Bulanan", "qty": 2}],
    }))?;
    document::insert(&mut ctx, &mut subscription)?;
    let name = subscription.0.base.name.clone();

    let filters = [("subscription", Value::from(name.as_str()))];
    let mut periods: Vec<(String, Decimal)> = ctx
        .store
        .find("Sales Invoice", &filters)?
        .iter()
        .map(|r| {
            let from = r
                .get("from_date")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            (from, number(r, "grand_total"))
        })
        .collect();
    periods.sort();
    assert_eq!(
        periods,
        [
            ("2026-10-22".to_string(), dec("200000")),
            ("2026-11-22".to_string(), dec("200000"))
        ]
    );
    let mut current: erp_accounts::subscription::Billing = document::get(&mut ctx, &name)?;
    assert_eq!(current.0.status.as_deref(), Some("Unpaid"));
    assert_eq!(
        current.0.next_billing_period_start,
        NaiveDate::from_ymd_opt(2026, 12, 22)
    );
    assert_eq!(
        current.0.next_billing_period_end,
        NaiveDate::from_ymd_opt(2027, 1, 21)
    );

    current.cancel_subscription(&mut ctx)?;
    assert_eq!(current.0.status.as_deref(), Some("Cancelled"));
    assert_eq!(
        message(current.cancel_subscription(&mut ctx)),
        "subscription is already cancelled."
    );
    current.restart(&mut ctx, None)?;
    assert_eq!(current.0.status.as_deref(), Some("Active"));
    assert!(current.0.cancelation_date.is_none());
    Ok(())
}

/// Invoice POS: kembalian dikurangkan dari kas, dan sisa yang dihapus masuk akun write off.
#[test]
fn pos_invoice_with_change_and_write_off() -> Result<()> {
    setup!(ctx);
    for (doctype, value) in [
        (
            "Mode of Payment",
            json!({"name": "Tunai", "mode_of_payment": "Tunai", "type": "Cash", "enabled": 1}),
        ),
        (
            "Mode of Payment Account",
            json!({"name": "M1", "parent": "Tunai", "parenttype": "Mode of Payment", "parentfield": "accounts",
                "idx": 1, "company": "_C", "default_account": "Kas - C"}),
        ),
    ] {
        let mut value = row(value)?;
        value.insert("docstatus".into(), Value::from(0));
        ctx.store.insert(doctype, value)?;
    }
    let pos = |paid: i64| -> Result<SalesInvoice> {
        let mut si = invoice(json!([{"item_name": "Jasa", "uom": "Nos", "qty": 1, "rate": 100_000}]))?;
        si.is_pos = true;
        si.account_for_change_amount = Some("Kas - C".into());
        si.payments = serde_json::from_value(json!([{"mode_of_payment": "Tunai", "amount": paid}]))?;
        Ok(si)
    };
    let mut si = pos(120_000)?;
    document::insert(&mut ctx, &mut si)?;
    assert_eq!(si.paid_amount.normalize(), dec("120000"));
    assert_eq!(si.change_amount.normalize(), dec("9000"));
    assert_eq!(si.payments[0].account.as_deref(), Some("Kas - C"));
    document::submit(&mut ctx, &mut si)?;
    assert_eq!(state(&mut ctx, &si.base.name)?, (dec("0"), "Paid".into()));
    assert_eq!(balance(&mut ctx, "Kas - C")?, dec("111000"));
    assert_eq!(balance(&mut ctx, "Piutang - C")?, dec("0"));

    let mut short = pos(100_000)?;
    short.write_off_amount = dec("11000");
    short.write_off_account = Some("Beban - C".into());
    document::insert(&mut ctx, &mut short)?;
    document::submit(&mut ctx, &mut short)?;
    assert_eq!(state(&mut ctx, &short.base.name)?, (dec("0"), "Paid".into()));
    assert_eq!(balance(&mut ctx, "Kas - C")?, dec("211000"));
    assert_eq!(balance(&mut ctx, "Beban - C")?, dec("11000"));
    assert_eq!(balance(&mut ctx, "Piutang - C")?, dec("0"));
    Ok(())
}

/// Sesi kasir: buka, jual, tutup; invoice yang sudah ditutup hanya batal lewat closing-nya.
#[test]
fn pos_session_open_sell_close() -> Result<()> {
    setup!(ctx);
    if ctx
        .store
        .find("User", &[("name", Value::from("Administrator"))])?
        .is_empty()
    {
        let user = json!({"name": "Administrator", "enabled": 1, "docstatus": 0});
        ctx.store.insert("User", row(user)?)?;
    } else {
        ctx.store
            .update("User", row(json!({"name": "Administrator", "enabled": 1}))?)?;
    }
    for (doctype, value) in [
        (
            "Mode of Payment",
            json!({"name": "Tunai", "mode_of_payment": "Tunai", "type": "Cash", "enabled": 1}),
        ),
        (
            "Mode of Payment Account",
            json!({"name": "M1", "parent": "Tunai", "parenttype": "Mode of Payment", "parentfield": "accounts",
                "idx": 1, "company": "_C", "default_account": "Kas - C"}),
        ),
        (
            "POS Profile",
            json!({"name": "Kasir", "company": "_C", "disabled": 0}),
        ),
    ] {
        let mut value = row(value)?;
        value.insert("docstatus".into(), Value::from(0));
        ctx.store.insert(doctype, value)?;
    }
    let mut opening: erp_accounts::PosOpeningEntry = serde_json::from_value(json!({
        "company": "_C", "pos_profile": "Kasir", "user": "Administrator",
        "period_start_date": "2026-12-22 08:00:00", "posting_date": "2026-12-22",
        "balance_details": [{"mode_of_payment": "Tunai", "opening_amount": 50_000}],
    }))?;
    document::insert(&mut ctx, &mut opening)?;
    document::submit(&mut ctx, &mut opening)?;
    assert_eq!(opening.status.as_deref(), Some("Open"));

    let mut si = invoice(json!([{"item_name": "Jasa", "uom": "Nos", "qty": 1, "rate": 100_000}]))?;
    si.is_pos = true;
    si.is_created_using_pos = true;
    si.pos_profile = Some("Kasir".into());
    si.account_for_change_amount = Some("Kas - C".into());
    si.payments = serde_json::from_value(json!([{"mode_of_payment": "Tunai", "amount": 120_000}]))?;
    document::insert(&mut ctx, &mut si)?;
    document::submit(&mut ctx, &mut si)?;
    let blocked = message(document::cancel(&mut ctx, &mut opening.clone()));
    assert!(blocked.contains("unconsolidated Invoices"), "{blocked}");

    let mut closing =
        erp_accounts::pos_session::make_closing_entry_from_opening(&mut ctx, &opening.base.name)?;
    assert_eq!(closing.grand_total.normalize(), dec("111000"));
    assert_eq!(
        closing.payment_reconciliation[0].expected_amount.normalize(),
        dec("161000")
    );
    document::insert(&mut ctx, &mut closing)?;
    document::submit(&mut ctx, &mut closing)?;
    let opened: erp_accounts::PosOpeningEntry = document::get(&mut ctx, &opening.base.name)?;
    assert_eq!(opened.status.as_deref(), Some("Closed"));
    let mut sold: SalesInvoice = document::get(&mut ctx, &si.base.name)?;
    assert_eq!(
        sold.pos_closing_entry.as_deref(),
        Some(closing.base.name.as_str())
    );
    let blocked = message(document::cancel(&mut ctx, &mut sold));
    assert!(blocked.contains("POS Closing Entry"), "{blocked}");

    let mut closed: erp_accounts::PosClosingEntry = document::get(&mut ctx, &closing.base.name)?;
    document::cancel(&mut ctx, &mut closed)?;
    let reopened: erp_accounts::PosOpeningEntry = document::get(&mut ctx, &opening.base.name)?;
    assert_eq!(reopened.status.as_deref(), Some("Open"));
    let released: SalesInvoice = document::get(&mut ctx, &si.base.name)?;
    assert!(released.pos_closing_entry.unwrap_or_default().is_empty());
    Ok(())
}

/// Sales dan Purchase Register: kolom akun dan pajak per faktur tersubmit.
#[test]
fn sales_register_lists_accounts_and_taxes() -> Result<()> {
    setup!(ctx);
    let mut si = invoice(json!([{"item_name": "Jasa", "uom": "Nos", "qty": 2, "rate": 50_000}]))?;
    document::insert(&mut ctx, &mut si)?;
    document::submit(&mut ctx, &mut si)?;
    let filters = row(json!({"company": "_C", "from_date": "2026-01-01", "to_date": "2026-12-31"}))?;
    let out = frappe_core::report::run(&mut ctx, "Sales Register", &filters)?;
    assert_eq!(out.result.len(), 2); // satu faktur dan baris Total
    let line = &out.result[0];
    assert_eq!(number(line, "penjualan___c"), dec("100000"));
    assert_eq!(number(line, "ppn_keluaran___c"), dec("11000"));
    assert_eq!(number(line, "net_total"), dec("100000"));
    assert_eq!(number(line, "tax_total"), dec("11000"));
    assert_eq!(number(line, "grand_total"), dec("111000"));
    assert_eq!(number(line, "outstanding_amount"), dec("111000"));
    let empty = frappe_core::report::run(&mut ctx, "Purchase Register", &filters)?;
    assert!(empty.result.is_empty());

    let detail = frappe_core::report::run(&mut ctx, "Item-wise Sales Register", &filters)?;
    let line = &detail.result[0];
    assert_eq!(number(line, "amount"), dec("100000"));
    assert_eq!(number(line, "ppn_keluaran___c_amount"), dec("11000"));
    assert_eq!(number(line, "total_tax"), dec("11000"));
    assert_eq!(number(line, "total"), dec("111000"));
    let mut grouped = filters.clone();
    grouped.insert("group_by".into(), Value::from("Customer"));
    let detail = frappe_core::report::run(&mut ctx, "Item-wise Sales Register", &grouped)?;
    // baris item, subtotal pihak, pemisah, dan total
    assert_eq!(detail.result.len(), 4);
    assert_eq!(number(&detail.result[3], "total"), dec("111000"));
    let scoped = row(json!({"companies": ["_C"], "report_date": "2026-12-31",
        "ageing_based_on": "Due Date", "range": "30, 60, 90, 120"}))?;
    let out = frappe_core::report::run(&mut ctx, "Consolidated Accounts Receivable", &scoped)?;
    assert_eq!(out.result[0].get("company"), Some(&Value::from("_C")));
    assert_eq!(number(&out.result[0], "outstanding"), dec("111000"));
    let out = frappe_core::report::run(&mut ctx, "Consolidated Accounts Receivable Summary", &scoped)?;
    assert_eq!(out.result.len(), 2); // satu baris pihak dan totalnya
    assert_eq!(number(&out.result[1], "outstanding"), dec("111000"));
    let out = frappe_core::report::run(&mut ctx, "Sales Payment Summary", &filters)?;
    assert_eq!(out.result.len(), 1);
    assert_eq!(number(&out.result[0], "sales_and_returns"), dec("100000"));
    assert_eq!(number(&out.result[0], "taxes"), dec("11000"));
    let trend = row(
        json!({"company": "_C", "fiscal_year": "2026", "period": "Quarterly",
        "based_on": "Customer"}),
    )?;
    let out = frappe_core::report::run(&mut ctx, "Sales Invoice Trends", &trend)?;
    assert_eq!(out.result.len(), 2); // satu pihak dan baris Total
    assert_eq!(number(&out.result[0], "total(amt)"), dec("100000"));
    assert_eq!(number(&out.result[1], "total(amt)"), dec("100000"));
    let none = frappe_core::report::run(&mut ctx, "Item-wise Purchase Register", &filters)?;
    assert!(none.result.is_empty());
    Ok(())
}

/// Endpoint Journal Entry: jurnal pembayaran faktur dan outstanding rujukan.
#[test]
fn journal_entry_against_invoice_endpoint() -> Result<()> {
    setup!(ctx);
    let values = [("default_bank_account", Value::from("Kas - C"))];
    frappe_core::store::set_value(ctx.store, "Company", "_C", &values)?;
    let mut si = invoice(json!([{"item_name": "Jasa", "uom": "Nos", "qty": 1, "rate": 100_000}]))?;
    document::insert(&mut ctx, &mut si)?;
    document::submit(&mut ctx, &mut si)?;
    let call = |ctx: &mut Ctx<'_>, path: &str, args: Value| -> Result<Value> {
        let path = format!("erpnext.accounts.doctype.journal_entry.{path}");
        frappe_core::method::execute(ctx, &path, "POST", row(args)?)
    };
    let found = call(
        &mut ctx,
        "journal_entry.get_outstanding",
        json!({"doctype": "Sales Invoice", "docname": si.base.name, "company": "_C",
            "account_currency": "IDR"}),
    )?;
    assert_eq!(found["credit_in_account_currency"], json!(111_000.0));
    assert_eq!(found["party"], json!("Budi"));
    let entry = call(
        &mut ctx,
        "mapper.get_payment_entry_against_invoice",
        json!({"dt": "Sales Invoice", "dn": si.base.name}),
    )?;
    let mut entry: erp_accounts::JournalEntry = serde_json::from_value(entry)?;
    assert_eq!(entry.total_debit.normalize(), dec("111000"));
    assert_eq!(entry.accounts[1].account.as_deref(), Some("Kas - C"));
    entry.naming_series = Some("ACC-JV-.YYYY.-".into());
    entry.cheque_no = Some("TRF-1".into());
    entry.cheque_date = entry.posting_date;
    document::insert(&mut ctx, &mut entry)?;
    document::submit(&mut ctx, &mut entry)?;
    let paid: SalesInvoice = document::get(&mut ctx, &si.base.name)?;
    assert!(paid.outstanding_amount.is_zero());
    Ok(())
}

/// Endpoint master Accounts: tahun buku, default company, party link, dan anak pohon.
#[test]
fn master_endpoints() -> Result<()> {
    setup!(ctx);
    let call = |ctx: &mut Ctx<'_>, path: &str, args: Value| -> Result<Value> {
        let path = format!("erpnext.accounts.{path}");
        frappe_core::method::execute(ctx, &path, "POST", row(args)?)
    };
    let year = call(&mut ctx, "utils.get_fiscal_year", json!({"date": "2026-05-05"}))?;
    assert_eq!(year, json!(["2026", "2026-01-01", "2026-12-31"]));
    let currency = call(
        &mut ctx,
        "utils.get_company_default",
        json!({"company": "_C", "fieldname": "default_currency"}),
    )?;
    assert_eq!(currency, json!("IDR"));
    let link = json!({"primary_role": "Customer", "primary_party": "Budi", "secondary_party": "PT Sumber"});
    let path = "doctype.party_link.party_link.create_party_link";
    let created = call(&mut ctx, path, link.clone())?;
    assert_eq!(created["secondary_role"], json!("Supplier"));
    let again = message(call(&mut ctx, path, link));
    assert!(again.contains("already linked"), "{again}");
    let roots = call(
        &mut ctx,
        "utils.get_children",
        json!({"doctype": "Account", "parent": "", "company": "_C", "is_root": 1}),
    )?;
    assert_eq!(roots.as_array().map(Vec::len), Some(9));
    Ok(())
}

/// Endpoint alat: bulk payment dua invoice satu supplier, akun pihak, jatuh tempo, dan merge akun.
#[test]
fn tool_endpoints() -> Result<()> {
    setup!(ctx);
    let call = |ctx: &mut Ctx<'_>, path: &str, args: Value| -> Result<Value> {
        let path = format!("erpnext.accounts.{path}");
        frappe_core::method::execute(ctx, &path, "POST", row(args)?)
    };
    let mut names = Vec::new();
    for bill in ["F-1", "F-2"] {
        let mut pi: PurchaseInvoice = serde_json::from_value(json!({"company": "_C",
            "supplier": "PT Sumber", "naming_series": "ACC-PINV-.YYYY.-",
            "buying_price_list": "Standard Buying", "bill_no": bill,
            "items": [{"item_name": "Jasa", "uom": "Nos", "qty": 1, "rate": 100_000}]}))?;
        document::insert(&mut ctx, &mut pi)?;
        document::submit(&mut ctx, &mut pi)?;
        names.push(json!({"voucher_no": pi.base.name}));
    }
    names.push(json!({"voucher_no": "ACC-PINV-TIDAK-ADA"}));
    let payable = call(
        &mut ctx,
        "bulk_payment.get_payable_invoices",
        json!({"invoices": names}),
    )?;
    assert_eq!(payable["payable"].as_array().map(Vec::len), Some(2));
    assert_eq!(payable["excluded"][0]["reason"], json!("Not available"));
    let done = call(
        &mut ctx,
        "bulk_payment.create_payment_entries",
        json!({"invoices": names}),
    )?;
    assert_eq!((&done["created"], &done["failed"]), (&json!(1), &json!(0)));

    let account = call(
        &mut ctx,
        "party.get_party_account",
        json!({"party_type": "Supplier", "party": "PT Sumber", "company": "_C"}),
    )?;
    assert_eq!(account, json!("Hutang - C"));
    let due = call(
        &mut ctx,
        "party.get_due_date",
        json!({"posting_date": "2026-03-01", "party_type": "Supplier", "party": "PT Sumber", "company": "_C"}),
    )?;
    assert_eq!(due, json!("2026-03-01"));

    ctx.store.insert(
        "Account",
        row(
            json!({"name": "Beban Lain - C", "account_name": "Beban Lain", "company": "_C", "is_group": 0,
            "report_type": "Profit and Loss", "account_type": "Expense Account", "account_currency": "IDR",
            "docstatus": 0, "lft": 0, "rgt": 0}),
        )?,
    )?;
    let merged = call(
        &mut ctx,
        "doctype.account.account.merge_account",
        json!({"old": "Beban Lain - C", "new": "Beban - C"}),
    )?;
    assert_eq!(merged, json!("Beban - C"));
    let wrong = message(call(
        &mut ctx,
        "doctype.account.account.merge_account",
        json!({"old": "Kas - C", "new": "Beban - C"}),
    ));
    assert!(wrong.starts_with("Merging is only possible"), "{wrong}");
    Ok(())
}

/// Laporan selisih kirim/terima terhadap tagihan dan item yang lama tidak terjual.
#[test]
fn billing_gap_reports() -> Result<()> {
    setup!(ctx);
    for (doctype, value) in [
        (
            "Item",
            json!({"name": "Barang", "item_code": "Barang", "item_name": "Barang",
            "is_stock_item": 1, "has_variants": 0, "disabled": 0, "docstatus": 0}),
        ),
        (
            "Territory",
            json!({"name": "Jawa", "lft": 1, "rgt": 2, "docstatus": 0}),
        ),
        (
            "Delivery Note",
            json!({"name": "DN-1", "company": "_C", "customer": "Budi", "status": "To Bill",
            "posting_date": "2026-03-01", "conversion_rate": 1, "is_return": 0, "docstatus": 1}),
        ),
        (
            "Delivery Note Item",
            json!({"name": "DNI-1", "parent": "DN-1", "parenttype": "Delivery Note",
            "idx": 1, "item_code": "Barang", "qty": 4, "conversion_factor": 1, "amount": 100_000,
            "base_amount": 100_000, "base_rate": 25_000, "billed_amt": 40_000, "docstatus": 1}),
        ),
        (
            "Purchase Invoice",
            json!({"name": "PI-1", "company": "_C", "supplier": "PT Sumber",
            "posting_date": "2026-03-02", "update_stock": 0, "is_return": 0, "is_opening": "No",
            "docstatus": 1}),
        ),
        (
            "Purchase Invoice Item",
            json!({"name": "PII-1", "parent": "PI-1", "parenttype": "Purchase Invoice",
            "idx": 1, "item_code": "Barang", "qty": 5, "conversion_factor": 1, "rate": 10, "amount": 50,
            "docstatus": 1}),
        ),
        (
            "Purchase Receipt",
            json!({"name": "PR-1", "company": "_C", "supplier": "PT Sumber",
            "posting_date": "2026-03-03", "is_return": 0, "docstatus": 1}),
        ),
        (
            "Purchase Receipt Item",
            json!({"name": "PRI-1", "parent": "PR-1",
            "parenttype": "Purchase Receipt", "idx": 1, "item_code": "Barang",
            "purchase_invoice_item": "PII-1", "received_qty": 2, "docstatus": 1}),
        ),
    ] {
        ctx.store.insert(doctype, row(value)?)?;
    }
    let filters = row(json!({"company": "_C", "posting_date": "2026-03-31"}))?;
    let out = frappe_core::report::run(&mut ctx, "Delivered Items To Be Billed", &filters)?;
    assert_eq!(number(&out.result[0], "pending_amount"), dec("60000"));
    let out = frappe_core::report::run(&mut ctx, "Billed Items To Be Received", &filters)?;
    assert_eq!(out.result.len(), 1);
    assert_eq!(number(&out.result[0], "received_qty"), dec("2"));
    let out = frappe_core::report::run(&mut ctx, "Received Items To Be Billed", &filters)?;
    assert!(out.result.is_empty());
    let filters = row(json!({"based_on": "Sales Invoice", "days": 30}))?;
    let out = frappe_core::report::run(&mut ctx, "Inactive Sales Items", &filters)?;
    assert_eq!(out.result.len(), 1);
    Ok(())
}

/// Payment Order dari Payment Request: request dipesan, dibayar lewat draft Payment Entry dari order.
#[test]
fn payment_order_pays_its_requests() -> Result<()> {
    setup!(ctx);
    let bank = json!({"name": "BCA - C", "account_name": "BCA", "company": "_C", "account": "Kas - C",
        "is_company_account": 1, "is_default": 1, "disabled": 0, "docstatus": 0});
    ctx.store.insert("Bank Account", row(bank)?)?;
    let mut pi: PurchaseInvoice = serde_json::from_value(json!({"company": "_C", "supplier": "PT Sumber",
        "naming_series": "ACC-PINV-.YYYY.-", "buying_price_list": "Standard Buying", "bill_no": "F-9",
        "items": [{"item_name": "Jasa", "uom": "Nos", "qty": 1, "rate": 250_000}]}))?;
    document::insert(&mut ctx, &mut pi)?;
    document::submit(&mut ctx, &mut pi)?;
    let args = row(json!({"dt": "Purchase Invoice", "dn": pi.base.name, "submit_doc": 1}))?;
    let request = erp_accounts::payment_request::make_payment_request(&mut ctx, &args)?;

    let supplier_bank = json!({"name": "Sumber - C", "account_name": "Sumber", "party_type": "Supplier",
        "party": "PT Sumber", "is_company_account": 0, "disabled": 0, "docstatus": 0});
    ctx.store.insert("Bank Account", row(supplier_bank)?)?;
    let mut draft = erp_accounts::payment_order::order_from_request(&mut ctx, &request.base.name, None)?;
    // rekening supplier wajib di baris order
    draft["references"][0]["bank_account"] = Value::from("Sumber - C");
    let mut order: erp_accounts::PaymentOrder = serde_json::from_value(draft)?;
    order.company_bank_account = Some("BCA - C".into());
    order.posting_date = Some(ctx.now().date());
    document::insert(&mut ctx, &mut order)?;
    document::submit(&mut ctx, &mut order)?;
    let status = |ctx: &mut Ctx<'_>, name: &str| -> Result<String> {
        let doc: erp_accounts::PaymentOrder = document::get(ctx, name)?;
        Ok(doc.status.unwrap_or_default())
    };
    assert_eq!(status(&mut ctx, &order.base.name)?, "Pending");

    let entry =
        erp_accounts::payment_order::make_payment_records(&mut ctx, &order.base.name, "PT Sumber", None)?;
    let again =
        erp_accounts::payment_order::make_payment_records(&mut ctx, &order.base.name, "PT Sumber", None);
    assert_eq!(
        message(again),
        "Payments are already created for Supplier PT Sumber"
    );
    let mut entry: PaymentEntry = document::get(&mut ctx, &entry)?;
    document::submit(&mut ctx, &mut entry)?;
    assert_eq!(status(&mut ctx, &order.base.name)?, "Completed");
    assert_eq!(balance(&mut ctx, "Hutang - C")?, Decimal::ZERO);

    document::cancel(&mut ctx, &mut entry)?;
    assert_eq!(status(&mut ctx, &order.base.name)?, "Pending");
    Ok(())
}

/// Draft Delivery Note dan Purchase Receipt dari invoice, serta dokumen antar company.
#[test]
fn invoice_mappers_build_drafts() -> Result<()> {
    setup!(ctx);
    let mut si = invoice(json!([{"item_name": "Jasa", "uom": "Nos", "qty": 2, "rate": 50_000}]))?;
    document::insert(&mut ctx, &mut si)?;
    document::submit(&mut ctx, &mut si)?;
    let note = erp_accounts::mappers::make_delivery_note(&mut ctx, &si.base.name)?;
    assert_eq!(note["doctype"], json!("Delivery Note"));
    assert_eq!(note["customer"], json!("Budi"));
    assert_eq!(note["items"][0]["si_detail"], json!(si.items[0].base.name));
    assert_eq!(note["items"][0]["against_sales_invoice"], json!(si.base.name));
    assert_eq!(number(&row(note["items"][0].clone())?, "qty"), dec("2"));
    assert_eq!(note["taxes"][0]["account_head"], json!("PPN Keluaran - C"));

    let mut pi: PurchaseInvoice = serde_json::from_value(json!({"company": "_C", "supplier": "PT Sumber",
        "naming_series": "ACC-PINV-.YYYY.-", "buying_price_list": "Standard Buying", "bill_no": "F-2",
        "items": [{"item_name": "Jasa", "uom": "Nos", "qty": 3, "rate": 10_000}]}))?;
    document::insert(&mut ctx, &mut pi)?;
    document::submit(&mut ctx, &mut pi)?;
    let receipt = erp_accounts::mappers::make_purchase_receipt(&mut ctx, &pi.base.name)?;
    assert_eq!(receipt["items"][0]["purchase_invoice"], json!(pi.base.name));
    assert_eq!(
        number(&row(receipt["items"][0].clone())?, "received_qty"),
        dec("3")
    );

    // antar company butuh pihak internal
    let missing =
        erp_accounts::mappers::make_inter_company_transaction(&mut ctx, "Sales Invoice", &si.base.name);
    assert!(message(missing).contains("No Supplier found"));
    Ok(())
}

/// Pendapatan ditangguhkan: invoice diposting ke akun tangguhan, lalu dibukukan per bulan.
#[test]
fn deferred_revenue_is_booked_per_month() -> Result<()> {
    setup!(ctx);
    ctx.store.insert(
        "Account",
        row(
            json!({"name": "Diterima Dimuka - C", "account_name": "Diterima Dimuka", "company": "_C",
            "is_group": 0, "report_type": "Balance Sheet", "account_type": "", "account_currency": "IDR",
            "docstatus": 0, "lft": 0, "rgt": 0}),
        )?,
    )?;
    let item = json!([{"item_name": "Langganan", "uom": "Nos", "qty": 1, "rate": 92_000,
        "enable_deferred_revenue": 1, "deferred_revenue_account": "Diterima Dimuka - C",
        "service_start_date": "2026-10-01", "service_end_date": "2026-12-31"}]);
    let mut si = invoice(item)?;
    si.set_posting_time = true;
    si.posting_date = Some("2026-10-01".parse().expect("tanggal"));
    document::insert(&mut ctx, &mut si)?;
    document::submit(&mut ctx, &mut si)?;
    assert_eq!(balance(&mut ctx, "Diterima Dimuka - C")?, dec("-92000"));

    let mut process: erp_accounts::ProcessDeferredAccounting =
        serde_json::from_value(json!({"company": "_C",
        "type": "Income", "posting_date": "2026-12-01", "start_date": "2026-10-01",
        "end_date": "2026-11-30"}))?;
    document::insert(&mut ctx, &mut process)?;
    document::submit(&mut ctx, &mut process)?;
    // 61 dari 92 hari: 31.000 (Oktober) + 30.000 (November)
    assert_eq!(balance(&mut ctx, "Diterima Dimuka - C")?, dec("-31000"));

    let filters = row(
        json!({"company": "_C", "type": "Revenue", "filter_based_on": "Date Range",
        "period_start_date": "2026-10-01", "period_end_date": "2026-12-31", "periodicity": "Monthly",
        "with_upcoming_postings": 1}),
    )?;
    let report = erp_accounts::reports::deferred::execute(&mut ctx, &filters)?;
    let total = report.result.last().expect("baris total");
    let at = |key: &str| total.get(key).and_then(Value::as_f64).unwrap_or(0.0).round() as i64;
    // dua bulan sudah dibukukan, Desember diperkirakan
    assert_eq!(
        (at("oct_2026"), at("nov_2026"), at("dec_2026")),
        (31_000, 30_000, 31_000)
    );

    document::cancel(&mut ctx, &mut process)?;
    assert_eq!(balance(&mut ctx, "Diterima Dimuka - C")?, dec("-92000"));
    Ok(())
}

/// Pembelian tunai dengan write off: utang langsung lunas.
#[test]
fn paid_purchase_invoice_with_write_off() -> Result<()> {
    setup!(ctx);
    let base = json!({"company": "_C", "supplier": "PT Sumber", "naming_series": "ACC-PINV-.YYYY.-",
        "items": [{"item_name": "Jasa", "uom": "Nos", "qty": 1, "rate": 100_000,
            "expense_account": "Beban - C"}]});
    let mut draft = base.clone();
    draft["is_paid"] = json!(1);
    draft["cash_bank_account"] = json!("Kas - C");
    draft["paid_amount"] = json!(99_000);
    // seperti Python: entri beban write off memakai cost center header atau write off cost center
    draft["write_off_cost_center"] = json!("Utama - C");
    let mut pi: PurchaseInvoice = serde_json::from_value(draft.clone())?;
    pi.write_off_amount = dec("5000");
    pi.write_off_account = Some("Beban - C".into());
    assert!(message(document::insert(&mut ctx, &mut pi)).contains("can not be greater than Grand Total"));

    let mut pi: PurchaseInvoice = serde_json::from_value(draft)?;
    pi.write_off_amount = dec("1000");
    pi.write_off_account = Some("Beban - C".into());
    document::insert(&mut ctx, &mut pi)?;
    document::submit(&mut ctx, &mut pi)?;
    let stored: PurchaseInvoice = document::get(&mut ctx, &pi.base.name)?;
    assert_eq!(stored.outstanding_amount.normalize(), dec("0"));
    assert_eq!(balance(&mut ctx, "Kas - C")?, dec("-99000"));
    // beban 100.000 dikurangi write off 1.000
    assert_eq!(balance(&mut ctx, "Beban - C")?, dec("99000"));
    Ok(())
}

/// Credit note sebagian mengurangi tagihan asal; sisanya lunas dan asal berstatus Credit Note Issued.
#[test]
fn credit_notes_reduce_the_original_invoice() -> Result<()> {
    setup!(ctx);
    let mut item = row(
        json!({"name": "Jasa A", "item_code": "Jasa A", "item_name": "Jasa A",
        "item_group": "Jasa", "is_stock_item": 0, "is_sales_item": 1, "stock_uom": "Nos"}),
    )?;
    item.insert("docstatus".into(), Value::from(0));
    ctx.store.insert("Item", item)?;
    let mut si = invoice(
        json!([{"item_code": "Jasa A", "item_name": "Jasa A", "uom": "Nos", "qty": 4,
        "rate": 25_000}]),
    )?;
    document::insert(&mut ctx, &mut si)?;
    document::submit(&mut ctx, &mut si)?;

    let draft = erp_accounts::returns::make_return(&mut ctx, "Sales Invoice", &si.base.name)?;
    let mut too_much: SalesInvoice = serde_json::from_value(draft.clone())?;
    too_much.items[0].qty = dec("-5");
    let error = message(document::insert(&mut ctx, &mut too_much));
    assert!(error.contains("Cannot return more than 4"), "{error}");

    let mut first: SalesInvoice = serde_json::from_value(draft)?;
    first.items[0].qty = dec("-1");
    document::insert(&mut ctx, &mut first)?;
    document::submit(&mut ctx, &mut first)?;
    let (outstanding, _) = state(&mut ctx, &si.base.name)?;
    assert_eq!(outstanding, dec("83250"));
    assert_eq!(balance(&mut ctx, "Piutang - C")?, dec("83250"));
    assert_eq!(state(&mut ctx, &first.base.name)?.1, "Return");

    let draft = erp_accounts::returns::make_return(&mut ctx, "Sales Invoice", &si.base.name)?;
    let mut rest: SalesInvoice = serde_json::from_value(draft)?;
    assert_eq!(rest.items[0].qty.normalize(), dec("-3"));
    document::insert(&mut ctx, &mut rest)?;
    document::submit(&mut ctx, &mut rest)?;
    assert_eq!(
        state(&mut ctx, &si.base.name)?,
        (dec("0"), "Credit Note Issued".to_string())
    );
    assert_eq!(balance(&mut ctx, "Penjualan - C")?, dec("0"));

    document::cancel(&mut ctx, &mut rest)?;
    assert_eq!(state(&mut ctx, &si.base.name)?.0, dec("83250"));
    Ok(())
}

/// Form Payment Entry: daftar tagihan terutang dan detail rujukannya.
#[test]
fn payment_form_lists_outstanding_invoices() -> Result<()> {
    setup!(ctx);
    let mut si = invoice(
        json!([{"item_code": "", "item_name": "Jasa", "uom": "Nos", "qty": 1,
        "rate": 100_000}]),
    )?;
    document::insert(&mut ctx, &mut si)?;
    document::submit(&mut ctx, &mut si)?;
    let mut partial = payment(&si.base.name, 11_000)?;
    document::insert(&mut ctx, &mut partial)?;
    document::submit(&mut ctx, &mut partial)?;

    let args = row(json!({"company": "_C", "party_type": "Customer", "party": "Budi",
        "party_account": "Piutang - C"}))?;
    let rows = erp_accounts::payment_api::get_outstanding_reference_documents(&mut ctx, args)?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["voucher_no"], json!(si.base.name));
    assert_eq!(number(&rows[0], "invoice_amount"), dec("111000"));
    assert_eq!(number(&rows[0], "outstanding_amount"), dec("100000"));
    assert_eq!(number(&rows[0], "payment_amount"), dec("11000"));

    // di luar rentang tanggal posting
    let args = row(json!({"company": "_C", "party_type": "Customer", "party": "Budi",
        "party_account": "Piutang - C", "to_posting_date": "2020-01-01"}))?;
    assert!(erp_accounts::payment_api::get_outstanding_reference_documents(&mut ctx, args)?.is_empty());

    let args = row(
        json!({"reference_doctype": "Sales Invoice", "reference_name": si.base.name,
        "party_account_currency": "IDR"}),
    )?;
    let details = row(erp_accounts::payment_api::get_reference_details(&mut ctx, &args)?)?;
    assert_eq!(number(&details, "total_amount"), dec("111000"));
    assert_eq!(number(&details, "outstanding_amount"), dec("100000"));
    assert_eq!(details["account"], json!("Piutang - C"));
    Ok(())
}

/// Catat pembayaran dua faktur sekaligus dengan write off sisa tagihan.
#[test]
fn record_payment_settles_several_invoices() -> Result<()> {
    setup!(ctx);
    let account = [("write_off_account", Value::from("Beban - C"))];
    frappe_core::store::set_value(ctx.store, "Company", "_C", &account)?;
    let mut names = Vec::new();
    for _ in 0..2 {
        let mut si = invoice(
            json!([{"item_code": "", "item_name": "Jasa", "uom": "Nos", "qty": 1,
            "rate": 100_000}]),
        )?;
        document::insert(&mut ctx, &mut si)?;
        document::submit(&mut ctx, &mut si)?;
        names.push(si.base.name.clone());
    }
    let values = row(
        json!({"party_amount": 221_000, "write_off": 1, "reference_no": "TRF-1",
        "reference_date": "2026-03-01"}),
    )?;
    let entry = erp_accounts::record_payment::record(&mut ctx, "Sales Invoice", &names, &values, true)?;
    assert_eq!(entry.references.len(), 2);
    for name in &names {
        assert_eq!(state(&mut ctx, name)?, (dec("0"), "Paid".to_string()));
    }
    assert_eq!(balance(&mut ctx, "Kas - C")?, dec("221000"));
    assert_eq!(balance(&mut ctx, "Beban - C")?, dec("1000"));
    Ok(())
}

/// Endpoint form: saldo bagan akun, dan qty antar company hanya untuk field yang dikenal.
#[test]
fn form_helpers_report_balances() -> Result<()> {
    setup!(ctx);
    let mut si = invoice(
        json!([{"item_code": "", "item_name": "Jasa", "uom": "Nos", "qty": 1,
        "rate": 100_000}]),
    )?;
    document::insert(&mut ctx, &mut si)?;
    document::submit(&mut ctx, &mut si)?;

    let args = row(json!({"company": "_C",
        "accounts": [{"value": "Piutang - C", "account_currency": "IDR"}]}))?;
    let path = "erpnext.accounts.utils.get_account_balances";
    let out = frappe_core::method::execute(&mut ctx, path, "GET", args)?;
    assert_eq!(number(&row(out[0].clone())?, "balance"), dec("111000"));

    let bad = row(
        json!({"reference_name": si.base.name, "doctype": "Purchase Invoice",
        "reference_fieldname": "rate"}),
    )?;
    let error = message(erp_accounts::form_api::received_items(&mut ctx, &bad));
    assert!(error.contains("Invalid field"), "{error}");
    Ok(())
}

/// Endpoint Pricing Rule menolak dokumen di luar daftar transaksi.
#[test]
fn pricing_rule_endpoint_checks_context() -> Result<()> {
    setup!(ctx);
    let path = "erpnext.accounts.doctype.pricing_rule.pricing_rule.apply_pricing_rule";
    let args = row(json!({"args": {"doctype": "User", "items": []}}))?;
    let error = message(frappe_core::method::execute(&mut ctx, path, "GET", args));
    assert!(error.contains("Invalid doctype"), "{error}");
    let args = row(json!({"args": {"doctype": "Sales Invoice", "company": "_C",
        "transaction_type": "selling", "items": []}}))?;
    let out = frappe_core::method::execute(&mut ctx, path, "GET", args)?;
    assert_eq!(out, json!([]));
    Ok(())
}

#[test]
fn advances_are_applied_on_submit_and_released_on_cancel() -> Result<()> {
    setup!(ctx);
    let mut advance: PaymentEntry = serde_json::from_value(json!({
        "payment_type": "Receive", "company": "_C", "party_type": "Customer", "party": "Budi",
        "paid_from": "Piutang - C", "paid_to": "Kas - C", "paid_amount": 40000,
    }))?;
    document::insert(&mut ctx, &mut advance)?;
    document::submit(&mut ctx, &mut advance)?;
    let mut si = invoice(
        json!([{"item_name": "Jasa A", "uom": "Nos", "qty": 1, "rate": 100000,
        "income_account": "Penjualan - C"}]),
    )?;
    si.allocate_advances_automatically = true;
    document::insert(&mut ctx, &mut si)?;
    assert_eq!(si.total_advance, dec("40000"));
    assert_eq!(si.outstanding_amount, dec("71000"));
    document::submit(&mut ctx, &mut si)?;
    assert_eq!(
        state(&mut ctx, &si.base.name)?,
        (dec("71000"), "Partly Paid".into())
    );
    let entry: PaymentEntry = document::get(&mut ctx, &advance.base.name)?;
    assert_eq!(entry.unallocated_amount, dec("0"));
    assert_eq!(entry.references.len(), 1);
    // GL tidak berubah: piutang = faktur dikurangi uang muka
    assert_eq!(balance(&mut ctx, "Piutang - C")?, dec("71000"));

    single::set_value(
        &mut ctx,
        "Accounts Settings",
        &[("unlink_payment_on_cancellation_of_invoice", json!(1))],
    )?;
    document::cancel(&mut ctx, &mut si)?;
    let entry: PaymentEntry = document::get(&mut ctx, &advance.base.name)?;
    assert_eq!(entry.unallocated_amount, dec("40000"));
    assert!(entry.references.is_empty());
    assert_eq!(balance(&mut ctx, "Piutang - C")?, dec("-40000"));
    Ok(())
}

/// Piutang USD dibayar ke kas IDR dengan kurs berbeda: selisih kurs dijurnal otomatis, batal mengembalikan.
#[test]
fn foreign_receivable_books_exchange_gain() -> Result<()> {
    setup!(ctx);
    for (name, kind, report, currency) in [
        ("Piutang USD", "Receivable", "Balance Sheet", "USD"),
        ("Selisih Kurs", "Income Account", "Profit and Loss", "IDR"),
    ] {
        ctx.store.insert(
            "Account",
            row(
                json!({"name": format!("{name} - C"), "account_name": name, "company": "_C", "is_group": 0,
                "report_type": report, "account_type": kind, "account_currency": currency, "docstatus": 0,
                "lft": 0, "rgt": 0}),
            )?,
        )?;
    }
    let values = [("exchange_gain_loss_account", json!("Selisih Kurs - C"))];
    frappe_core::store::set_value(ctx.store, "Company", "_C", &values)?;
    let mut si = invoice(json!([{"item_name": "Jasa", "uom": "Nos", "qty": 1, "rate": 100,
        "income_account": "Penjualan - C"}]))?;
    si.currency = Some("USD".into());
    si.conversion_rate = dec("15000");
    si.debit_to = Some("Piutang USD - C".into());
    si.taxes.clear();
    document::insert(&mut ctx, &mut si)?;
    document::submit(&mut ctx, &mut si)?;
    assert_eq!(state(&mut ctx, &si.base.name)?, (dec("100"), "Unpaid".into()));

    let mut pe: PaymentEntry = serde_json::from_value(json!({"payment_type": "Receive", "company": "_C",
        "party_type": "Customer", "party": "Budi", "naming_series": "ACC-PAY-.YYYY.-",
        "paid_from": "Piutang USD - C", "paid_to": "Kas - C", "paid_amount": 100,
        "source_exchange_rate": 15500,
        "references": [{"reference_doctype": "Sales Invoice", "reference_name": si.base.name,
            "allocated_amount": 100}]}))?;
    document::insert(&mut ctx, &mut pe)?;
    assert_eq!(pe.received_amount, dec("1550000"));
    assert_eq!(pe.difference_amount, dec("0"));
    document::submit(&mut ctx, &mut pe)?;
    assert_eq!(state(&mut ctx, &si.base.name)?, (dec("0"), "Paid".into()));
    assert_eq!(balance(&mut ctx, "Kas - C")?, dec("1550000"));
    assert_eq!(balance(&mut ctx, "Piutang USD - C")?, dec("0"));
    assert_eq!(balance(&mut ctx, "Selisih Kurs - C")?, dec("-50000"));

    document::cancel(&mut ctx, &mut pe)?;
    assert_eq!(state(&mut ctx, &si.base.name)?.0, dec("100"));
    assert_eq!(balance(&mut ctx, "Piutang USD - C")?, dec("1500000"));
    assert_eq!(balance(&mut ctx, "Selisih Kurs - C")?, dec("0"));
    Ok(())
}

/// Mode POS Invoice: tanpa GL sampai closing menggabungkannya menjadi satu Sales Invoice.
#[test]
fn pos_invoices_are_merged_on_closing() -> Result<()> {
    setup!(ctx);
    if ctx
        .store
        .find("User", &[("name", Value::from("Administrator"))])?
        .is_empty()
    {
        let user = json!({"name": "Administrator", "enabled": 1, "docstatus": 0});
        ctx.store.insert("User", row(user)?)?;
    } else {
        ctx.store
            .update("User", row(json!({"name": "Administrator", "enabled": 1}))?)?;
    }
    for (doctype, value) in [
        (
            "Mode of Payment",
            json!({"name": "Tunai", "mode_of_payment": "Tunai", "type": "Cash", "enabled": 1}),
        ),
        (
            "Mode of Payment Account",
            json!({"name": "M1", "parent": "Tunai", "parenttype": "Mode of Payment", "parentfield": "accounts",
                "idx": 1, "company": "_C", "default_account": "Kas - C"}),
        ),
        (
            "POS Profile",
            json!({"name": "Kasir", "company": "_C", "disabled": 0}),
        ),
    ] {
        let mut value = row(value)?;
        value.insert("docstatus".into(), Value::from(0));
        ctx.store.insert(doctype, value)?;
    }
    single::set_value(
        &mut ctx,
        "POS Settings",
        &[("invoice_type", json!("POS Invoice"))],
    )?;
    let mut opening: erp_accounts::PosOpeningEntry = serde_json::from_value(json!({
        "company": "_C", "pos_profile": "Kasir", "user": "Administrator",
        "period_start_date": "2026-12-22 08:00:00", "posting_date": "2026-12-22",
        "balance_details": [{"mode_of_payment": "Tunai", "opening_amount": 0}],
    }))?;
    document::insert(&mut ctx, &mut opening)?;
    document::submit(&mut ctx, &mut opening)?;

    let mut names = Vec::new();
    for qty in [1, 2] {
        let mut sale: erp_accounts::PosInvoice = serde_json::from_value(json!({
            "company": "_C", "customer": "Budi", "naming_series": "ACC-PSINV-.YYYY.-", "is_pos": 1,
            "pos_profile": "Kasir", "account_for_change_amount": "Kas - C", "due_date": "2026-12-31",
            "selling_price_list": "Standard Selling",
            "items": [{"item_name": "Jasa", "uom": "Nos", "qty": qty, "rate": 100_000,
                "income_account": "Penjualan - C"}],
            "taxes": [{"charge_type": "On Net Total", "account_head": "PPN Keluaran - C",
                "description": "PPN 11%", "rate": 11}],
            "payments": [{"mode_of_payment": "Tunai", "amount": 111_000 * qty}],
        }))?;
        document::insert(&mut ctx, &mut sale)?;
        document::submit(&mut ctx, &mut sale)?;
        assert_eq!(sale.status.as_deref(), Some("Paid"));
        names.push(sale.base.name.clone());
    }
    assert_eq!(balance(&mut ctx, "Kas - C")?, dec("0"));

    let mut closing =
        erp_accounts::pos_session::make_closing_entry_from_opening(&mut ctx, &opening.base.name)?;
    assert_eq!(closing.pos_invoices.len(), 2);
    assert_eq!(closing.grand_total.normalize(), dec("333000"));
    document::insert(&mut ctx, &mut closing)?;
    document::submit(&mut ctx, &mut closing)?;
    assert_eq!(balance(&mut ctx, "Kas - C")?, dec("333000"));
    assert_eq!(balance(&mut ctx, "Penjualan - C")?, dec("-300000"));
    assert_eq!(balance(&mut ctx, "PPN Keluaran - C")?, dec("-33000"));
    assert_eq!(balance(&mut ctx, "Piutang - C")?, dec("0"));
    let mut sold: erp_accounts::PosInvoice = document::get(&mut ctx, &names[0])?;
    assert_eq!(sold.status.as_deref(), Some("Consolidated"));
    let consolidated = sold.consolidated_invoice.clone().unwrap_or_default();
    let merged: SalesInvoice = document::get(&mut ctx, &consolidated)?;
    assert_eq!(merged.items.len(), 2);
    let blocked = message(document::cancel(&mut ctx, &mut sold));
    assert!(blocked.contains("Sales Invoice"), "{blocked}");

    let mut closed: erp_accounts::PosClosingEntry = document::get(&mut ctx, &closing.base.name)?;
    document::cancel(&mut ctx, &mut closed)?;
    assert_eq!(balance(&mut ctx, "Kas - C")?, dec("0"));
    let released: erp_accounts::PosInvoice = document::get(&mut ctx, &names[0])?;
    assert_eq!(released.status.as_deref(), Some("Paid"));
    assert!(released.consolidated_invoice.unwrap_or_default().is_empty());
    Ok(())
}

#[test]
fn pos_form_endpoints_check_input() -> Result<()> {
    setup!(ctx);
    let path = "erpnext.accounts.doctype.pos_invoice.pos_invoice.make_merge_log";
    let out = frappe_core::method::execute(&mut ctx, path, "POST", row(json!({"invoices": []}))?);
    assert!(message(out).contains("At least one invoice"));
    let path = "erpnext.accounts.doctype.sales_invoice.sales_invoice.set_missing_values";
    let doc = json!({"doc": {"company": "_C", "customer": "Budi",
        "items": [{"item_name": "Jasa", "qty": 1, "rate": 100}]}});
    let filled = frappe_core::method::execute(&mut ctx, path, "POST", row(doc)?)?;
    assert_eq!(filled.get("debit_to"), Some(&json!("Piutang - C")));
    Ok(())
}
