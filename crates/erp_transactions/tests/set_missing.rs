//! `set_missing_values`: default pihak (akun, jatuh tempo, alamat, kontak, price list, Tax Rule, termin), nilai
//! baris dari `get_item_details`, dan pajak dari template, untuk Sales Order, Sales Invoice, dan Purchase
//! Invoice. DocType transaksi di sini DocType uji kecil (DocType aslinya ada di crate modul).

use erp_transactions::accounts_controller::{
    validate_enabled_taxes_and_charges, validate_tax_account_company,
};
use erp_transactions::set_missing::set_missing_values;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{Map, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, test_store};

/// DocType induk dan baris itemnya.
fn doctypes(name: &str) -> [String; 2] {
    let data = |fields: &[&str], kind: &str| {
        fields
            .iter()
            .map(|f| format!(r#"{{"fieldname": "{f}", "fieldtype": "{kind}"}}"#))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let text = data(
        &[
            "company",
            "customer",
            "customer_name",
            "customer_group",
            "territory",
            "supplier",
            "supplier_name",
            "supplier_group",
            "selling_price_list",
            "buying_price_list",
            "price_list_currency",
            "currency",
            "tax_category",
            "customer_address",
            "supplier_address",
            "contact_person",
            "contact_email",
            "payment_terms_template",
            "debit_to",
            "credit_to",
            "party_account_currency",
            "cost_center",
        ],
        "Data",
    );
    let dates = data(
        &[
            "transaction_date",
            "posting_date",
            "bill_date",
            "due_date",
            "delivery_date",
        ],
        "Date",
    );
    let numbers = data(&["conversion_rate", "plc_conversion_rate"], "Float");
    let checks = data(&["apply_tds"], "Check");
    let item_text = data(
        &[
            "item_code",
            "item_name",
            "uom",
            "stock_uom",
            "warehouse",
            "cost_center",
            "item_group",
        ],
        "Data",
    );
    let item_numbers = data(
        &["qty", "stock_qty", "conversion_factor", "price_list_rate", "rate"],
        "Float",
    );
    let item_dates = data(&["delivery_date"], "Date");
    [
        format!(
            r#"{{"name": "{name}", "module": "Test", "autoname": "Prompt", "is_submittable": 1, "fields": [
            {text}, {dates}, {numbers}, {checks},
            {{"fieldname": "taxes_and_charges", "fieldtype": "Link",
             "options": "Sales Taxes and Charges Template"}},
            {{"fieldname": "items", "fieldtype": "Table", "options": "{name} Item"}},
            {{"fieldname": "taxes", "fieldtype": "Table", "options": "Sales Taxes and Charges"}},
            {{"fieldname": "sales_team", "fieldtype": "Table", "options": "Sales Team"}}]}}"#
        ),
        format!(
            r#"{{"name": "{name} Item", "module": "Test", "istable": 1, "fields": [
            {item_text}, {item_numbers}, {item_dates}]}}"#
        ),
    ]
}

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    erp_party::register(&mut reg)?;
    for name in ["Sales Order", "Sales Invoice", "Purchase Invoice"] {
        let [parent, child] = doctypes(name);
        reg.load_json(&[&parent, &child])?;
    }
    Ok(reg)
}

fn insert(ctx: &mut Ctx<'_>, doctype: &str, v: Value) -> Result<()> {
    let mut r: Row = v.as_object().cloned().unwrap_or_default();
    r.entry("docstatus").or_insert(Value::from(0));
    ctx.store.insert(doctype, r)
}

fn child(ctx: &mut Ctx<'_>, doctype: &str, parent: (&str, &str, &str), v: Value) -> Result<()> {
    let (parenttype, name, field) = parent;
    let mut r: Map<String, Value> = v.as_object().cloned().unwrap_or_default();
    r.insert("name".into(), Value::from(format!("{name}-{field}-1")));
    r.insert("parent".into(), Value::from(name));
    r.insert("parenttype".into(), Value::from(parenttype));
    r.insert("parentfield".into(), Value::from(field));
    r.insert("idx".into(), Value::from(1));
    insert(ctx, doctype, Value::Object(r))
}

fn fixtures(ctx: &mut Ctx<'_>) -> Result<()> {
    insert(
        ctx,
        "Currency",
        json!({"name": "IDR", "currency_name": "IDR", "enabled": 1}),
    )?;
    insert(
        ctx,
        "Company",
        json!({"name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR",
            "default_receivable_account": "Piutang - C", "default_payable_account": "Hutang - C",
            "cost_center": "Utama - C", "enable_perpetual_inventory": 0}),
    )?;
    for (name, kind) in [
        ("Piutang - C", "Receivable"),
        ("Hutang - C", "Payable"),
        ("PPN - C", "Tax"),
    ] {
        insert(
            ctx,
            "Account",
            json!({"name": name, "account_name": name, "company": "_C", "account_type": kind,
                "account_currency": "IDR", "is_group": 0}),
        )?;
    }
    insert(
        ctx,
        "Item Group",
        json!({"name": "_G", "item_group_name": "_G", "is_group": 0, "lft": 1, "rgt": 2}),
    )?;
    insert(
        ctx,
        "Item",
        json!({"name": "I1", "item_code": "I1", "item_name": "Barang I1", "description": "Barang", "item_group": "_G",
            "stock_uom": "Nos", "is_stock_item": 0, "is_sales_item": 1, "is_purchase_item": 1, "disabled": 0,
            "has_variants": 0}),
    )?;
    child(
        ctx,
        "Item Default",
        ("Item", "I1", "item_defaults"),
        json!({"company": "_C", "default_supplier": "S1"}),
    )?;
    for (name, selling, rate) in [("Jual", 1, 1000.0), ("Beli", 0, 900.0)] {
        insert(
            ctx,
            "Price List",
            json!({"name": name, "price_list_name": name, "currency": "IDR", "enabled": 1, "selling": selling,
                "buying": 1 - selling, "price_not_uom_dependent": 0}),
        )?;
        insert(
            ctx,
            "Item Price",
            json!({"name": name, "item_code": "I1", "price_list": name, "uom": "Nos", "customer": Value::Null,
                "supplier": Value::Null, "batch_no": Value::Null, "packing_unit": 0, "price_list_rate": rate,
                "valid_from": "2026-01-01", "valid_upto": Value::Null, "currency": "IDR", "selling": selling,
                "buying": 1 - selling}),
        )?;
    }
    insert(
        ctx,
        "Customer Group",
        json!({"name": "CG", "customer_group_name": "CG", "is_group": 0, "lft": 1, "rgt": 2}),
    )?;
    insert(
        ctx,
        "Supplier Group",
        json!({"name": "SG", "supplier_group_name": "SG", "is_group": 0, "lft": 1, "rgt": 2}),
    )?;
    insert(
        ctx,
        "Payment Terms Template",
        json!({"name": "T30", "template_name": "T30"}),
    )?;
    child(
        ctx,
        "Payment Terms Template Detail",
        ("Payment Terms Template", "T30", "terms"),
        json!({"due_date_based_on": "Day(s) after invoice date", "credit_days": 30, "invoice_portion": 100.0}),
    )?;
    insert(
        ctx,
        "Customer",
        json!({"name": "C1", "customer_name": "Toko Maju", "customer_group": "CG", "territory": "T1",
            "default_price_list": "Jual", "payment_terms": "T30", "disabled": 0}),
    )?;
    child(
        ctx,
        "Sales Team",
        ("Customer", "C1", "sales_team"),
        json!({"sales_person": "Ani", "allocated_percentage": 100.0}),
    )?;
    insert(
        ctx,
        "Supplier",
        json!({"name": "S1", "supplier_name": "Pemasok", "supplier_group": "SG", "default_price_list": "Beli",
            "payment_terms": "T30", "tax_withholding_category": "TDS", "disabled": 0}),
    )?;
    insert(
        ctx,
        "Address",
        json!({"name": "A1", "address_title": "Toko", "city": "Jakarta", "is_primary_address": 1, "disabled": 0}),
    )?;
    child(
        ctx,
        "Dynamic Link",
        ("Address", "A1", "links"),
        json!({"link_doctype": "Customer", "link_name": "C1"}),
    )?;
    insert(
        ctx,
        "Contact",
        json!({"name": "K1", "first_name": "Budi", "full_name": "Budi", "email_id": "budi@example.com",
            "is_primary_contact": 1}),
    )?;
    child(
        ctx,
        "Dynamic Link",
        ("Contact", "K1", "links"),
        json!({"link_doctype": "Customer", "link_name": "C1"}),
    )?;
    insert(
        ctx,
        "Sales Taxes and Charges Template",
        json!({"name": "PPN 11", "title": "PPN 11", "company": "_C", "disabled": 0}),
    )?;
    child(
        ctx,
        "Sales Taxes and Charges",
        ("Sales Taxes and Charges Template", "PPN 11", "taxes"),
        json!({"charge_type": "On Net Total", "account_head": "PPN - C", "rate": 11.0, "description": "PPN"}),
    )?;
    // aturan dengan kota lebih banyak kunci yang cocok daripada aturan umum berprioritas lebih tinggi
    for (name, template, city, priority) in [
        ("TR0", "Umum", Value::Null, 9),
        ("TR1", "PPN 11", Value::from("Jakarta"), 1),
    ] {
        insert(
            ctx,
            "Tax Rule",
            json!({"name": name, "tax_type": "Sales", "sales_tax_template": template, "company": "_C",
                "billing_city": city, "priority": priority}),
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
            NaiveDate::from_ymd_opt(2026, 12, 23)
                .and_then(|d| d.and_hms_opt(8, 0, 0))
                .unwrap_or_default()
        };
        fixtures(&mut $ctx)?;
    };
}

fn txt<'v>(v: &'v Value, key: &str) -> &'v str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn num(v: &Value, key: &str) -> f64 {
    match v.get(key) {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => s.parse().unwrap_or(f64::NAN),
        _ => f64::NAN,
    }
}

#[test]
fn sales_order_defaults_from_customer() -> Result<()> {
    setup!(ctx);
    let mut doc = json!({"company": "_C", "customer": "C1", "transaction_date": "2026-05-10",
        "delivery_date": "2026-05-20", "items": [{"item_code": "I1", "qty": 2}]});
    set_missing_values(&mut ctx, "Sales Order", &mut doc, false)?;
    for (field, expected) in [
        ("customer_name", "Toko Maju"),
        ("customer_group", "CG"),
        ("territory", "T1"),
        ("selling_price_list", "Jual"),
        ("currency", "IDR"),
        ("price_list_currency", "IDR"),
        ("customer_address", "A1"),
        ("contact_person", "K1"),
        ("contact_email", "budi@example.com"),
        ("payment_terms_template", "T30"),
        ("taxes_and_charges", "PPN 11"),
    ] {
        assert_eq!(txt(&doc, field), expected, "{field}: {doc}");
    }
    assert_eq!(num(&doc, "conversion_rate"), 1.0);
    assert_eq!(num(&doc, "plc_conversion_rate"), 1.0);
    // bukan invoice: akun piutang tidak diisi
    assert_eq!(txt(&doc, "debit_to"), "");
    assert_eq!(txt(&doc["sales_team"][0], "sales_person"), "Ani");
    assert_eq!(txt(&doc["taxes"][0], "account_head"), "PPN - C");
    assert_eq!(num(&doc["taxes"][0], "rate"), 11.0);
    assert!(doc["taxes"][0].get("parent").is_none());
    let item = &doc["items"][0];
    assert_eq!(txt(item, "item_name"), "Barang I1");
    assert_eq!(txt(item, "uom"), "Nos");
    assert_eq!(num(item, "conversion_factor"), 1.0);
    assert_eq!(num(item, "price_list_rate"), 1000.0);
    assert_eq!(txt(item, "cost_center"), "Utama - C");
    assert_eq!(txt(item, "delivery_date"), "2026-05-20");

    // nilai yang sudah diisi pengguna tidak ditimpa; saat validasi pajak tidak diisi dari template
    let mut doc = json!({"company": "_C", "customer": "C1", "transaction_date": "2026-05-10",
        "customer_name": "Nama Lain", "taxes_and_charges": "PPN 11",
        "items": [{"item_code": "I1", "qty": 1, "price_list_rate": 750.0, "cost_center": "Cabang - C"}]});
    set_missing_values(&mut ctx, "Sales Order", &mut doc, true)?;
    assert_eq!(txt(&doc, "customer_name"), "Nama Lain");
    assert!(
        doc.get("taxes")
            .is_none_or(|t| t.as_array().is_some_and(Vec::is_empty))
    );
    assert_eq!(num(&doc["items"][0], "price_list_rate"), 750.0);
    assert_eq!(txt(&doc["items"][0], "cost_center"), "Cabang - C");
    Ok(())
}

#[test]
fn invoices_get_party_account_and_due_date() -> Result<()> {
    setup!(ctx);
    let mut sales = json!({"company": "_C", "customer": "C1", "posting_date": "2026-05-10",
        "items": [{"item_code": "I1", "qty": 1}]});
    set_missing_values(&mut ctx, "Sales Invoice", &mut sales, false)?;
    assert_eq!(txt(&sales, "debit_to"), "Piutang - C");
    assert_eq!(txt(&sales, "party_account_currency"), "IDR");
    assert_eq!(txt(&sales, "due_date"), "2026-06-09");
    assert_eq!(num(&sales["items"][0], "price_list_rate"), 1000.0);

    // supplier dari default item; jatuh tempo dari tanggal tagihan supplier
    let mut purchase = json!({"company": "_C", "posting_date": "2026-05-10", "bill_date": "2026-05-01",
        "currency": "IDR", "items": [{"item_code": "I1", "qty": 1}]});
    set_missing_values(&mut ctx, "Purchase Invoice", &mut purchase, false)?;
    for (field, expected) in [
        ("supplier", "S1"),
        ("supplier_name", "Pemasok"),
        ("credit_to", "Hutang - C"),
        ("due_date", "2026-05-31"),
        ("buying_price_list", "Beli"),
    ] {
        assert_eq!(txt(&purchase, field), expected, "{field}: {purchase}");
    }
    assert_eq!(num(&purchase, "conversion_rate"), 1.0);
    assert_eq!(num(&purchase["items"][0], "price_list_rate"), 900.0);
    assert!(purchase.get("apply_tds").is_none());

    let mut purchase = json!({"company": "_C", "supplier": "S1", "posting_date": "2026-05-10",
        "items": [{"item_code": "I1", "qty": 1}]});
    set_missing_values(&mut ctx, "Purchase Invoice", &mut purchase, false)?;
    assert_eq!(num(&purchase, "apply_tds"), 1.0);
    assert_eq!(txt(&purchase, "due_date"), "2026-06-09");
    Ok(())
}

#[test]
fn tax_template_and_tax_account_validations() -> Result<()> {
    setup!(ctx);
    let message = |r: Result<()>| r.err().map(|e| e.to_string()).unwrap_or_default();
    let doc = json!({"company": "_C", "taxes_and_charges": "PPN 11",
        "taxes": [{"idx": 1, "account_head": "PPN - C"}]});
    validate_enabled_taxes_and_charges(&mut ctx, "Sales Invoice", &doc)?;
    validate_tax_account_company(&mut ctx, &doc)?;

    let other = json!({"company": "_Lain", "taxes": [{"idx": 2, "account_head": "PPN - C"}]});
    assert_eq!(
        message(validate_tax_account_company(&mut ctx, &other)),
        "Row #2: Account PPN - C does not belong to company _Lain"
    );
    let party = json!({"company": "_C", "taxes": [{"idx": 1, "account_head": "Piutang - C"}]});
    assert!(message(validate_tax_account_company(&mut ctx, &party)).contains("is a Receivable account"));

    insert(
        &mut ctx,
        "Sales Taxes and Charges Template",
        json!({"name": "Mati", "title": "Mati", "company": "_C", "disabled": 1}),
    )?;
    let disabled = json!({"company": "_C", "taxes_and_charges": "Mati"});
    assert_eq!(
        message(validate_enabled_taxes_and_charges(
            &mut ctx,
            "Sales Invoice",
            &disabled
        )),
        "Sales Taxes and Charges Template 'Mati' is disabled"
    );
    Ok(())
}
