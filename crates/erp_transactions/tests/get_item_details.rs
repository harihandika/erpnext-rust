//! `get_item_details` (TRX-04-022): akun dan gudang default, satuan dan faktor konversi, template pajak item dan
//! `item_tax_rate`, kode item pihak, harga Price List (harga pihak, satuan stok, packing unit, masa berlaku, kurs),
//! stok Bin, valuasi, lead time, dan validasi item.
//!
//! Skenario mengikuti `erpnext/stock/tests/test_get_item_details.py`, `stock/doctype/item_price/test_item_price.py`,
//! dan `stock/doctype/item/test_item.py`. Sales Order di sini DocType uji kecil (DocType aslinya ada di crate
//! modul).

use erp_transactions::get_item_details::{get_conversion_factor, get_item_details, get_uom_conv_factor};
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{Map, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, test_store};

const DOCTYPES: &[&str] = &[
    r#"{"name": "Sales Order", "module": "Test", "autoname": "Prompt", "is_submittable": 1, "fields": [
        {"fieldname": "company", "fieldtype": "Link", "options": "Company"},
        {"fieldname": "transaction_date", "fieldtype": "Date"},
        {"fieldname": "currency", "fieldtype": "Data"},
        {"fieldname": "conversion_rate", "fieldtype": "Float", "label": "Exchange Rate", "precision": "9"},
        {"fieldname": "selling_price_list", "fieldtype": "Data"},
        {"fieldname": "price_list_currency", "fieldtype": "Data"},
        {"fieldname": "plc_conversion_rate", "fieldtype": "Float", "label": "Price List Exchange Rate",
         "precision": "9"}]}"#,
    r#"{"name": "Sales Order Item", "module": "Test", "istable": 1, "fields": [
        {"fieldname": "item_code", "fieldtype": "Data"}, {"fieldname": "qty", "fieldtype": "Float"},
        {"fieldname": "stock_qty", "fieldtype": "Float"},
        {"fieldname": "company_total_stock", "fieldtype": "Float"}]}"#,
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

fn num(v: &Value, key: &str) -> f64 {
    match v.get(key) {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => s.parse().unwrap_or(f64::NAN),
        _ => f64::NAN,
    }
}

fn txt<'v>(v: &'v Value, key: &str) -> &'v str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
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

fn insert(ctx: &mut Ctx<'_>, doctype: &str, v: Value) -> Result<()> {
    let mut r = row(v);
    r.entry("docstatus").or_insert(Value::from(0));
    ctx.store.insert(doctype, r)
}

/// Baris anak `parent_type.field` ke-`idx`.
fn child(ctx: &mut Ctx<'_>, doctype: &str, parent: (&str, &str, &str), idx: usize, v: Value) -> Result<()> {
    let (parenttype, name, field) = parent;
    let mut r: Map<String, Value> = row(v);
    r.insert("name".into(), Value::from(format!("{name}-{field}-{idx}")));
    r.insert("parent".into(), Value::from(name));
    r.insert("parenttype".into(), Value::from(parenttype));
    r.insert("parentfield".into(), Value::from(field));
    r.insert("idx".into(), Value::from(idx));
    insert(ctx, doctype, Value::Object(r))
}

fn fixtures(ctx: &mut Ctx<'_>) -> Result<()> {
    for currency in ["IDR", "USD"] {
        insert(
            ctx,
            "Currency",
            json!({"name": currency, "currency_name": currency, "enabled": 1}),
        )?;
    }
    insert(
        ctx,
        "Company",
        json!({"name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR",
            "default_income_account": "Penjualan - C", "default_expense_account": "HPP - C",
            "service_expense_account": "Jasa - C", "cost_center": "Utama - C"}),
    )?;
    for (name, company) in [("PPN - C", "_C"), ("Ongkir - C", "_C"), ("PPN - X", "_X")] {
        insert(
            ctx,
            "Account",
            json!({"name": name, "account_name": name, "company": company, "is_group": 0, "lft": 0, "rgt": 0}),
        )?;
    }
    insert(
        ctx,
        "Currency Exchange",
        json!({"name": "CE-1", "date": "2026-12-01", "from_currency": "USD", "to_currency": "IDR",
            "exchange_rate": 16000.0, "for_buying": 1, "for_selling": 1}),
    )?;
    for (name, group, lft, rgt) in [
        ("Semua Gudang - C", 1, 1, 6),
        ("Toko - C", 0, 2, 3),
        ("Jadi - C", 0, 4, 5),
    ] {
        let parent = if group == 1 {
            Value::Null
        } else {
            Value::from("Semua Gudang - C")
        };
        insert(
            ctx,
            "Warehouse",
            json!({"name": name, "warehouse_name": name, "company": "_C", "is_group": group,
                "parent_warehouse": parent, "lft": lft, "rgt": rgt, "disabled": 0}),
        )?;
    }
    for (name, warehouse, actual, projected, reserved, valuation) in [
        ("BIN-1", "Toko - C", 10.0, 8.0, 2.0, 50.0),
        ("BIN-2", "Jadi - C", 5.0, 5.0, 0.0, 60.0),
    ] {
        insert(
            ctx,
            "Bin",
            json!({"name": name, "item_code": "_I", "warehouse": warehouse, "actual_qty": actual,
                "projected_qty": projected, "reserved_qty": reserved, "valuation_rate": valuation}),
        )?;
    }

    // Item Group `_G` (template pajak di grup) di bawah `_Root`
    insert(
        ctx,
        "Item Group",
        json!({"name": "_Root", "item_group_name": "_Root", "is_group": 1, "lft": 1, "rgt": 4}),
    )?;
    insert(
        ctx,
        "Item Group",
        json!({"name": "_G", "item_group_name": "_G", "is_group": 0, "parent_item_group": "_Root",
            "lft": 2, "rgt": 3}),
    )?;
    for (name, company, rows) in [
        ("T10 - C", "_C", vec![("PPN - C", 10.0, 0), ("PPN - X", 11.0, 0)]),
        ("T5 - C", "_C", vec![("PPN - C", 5.0, 0)]),
        ("T0 - C", "_C", vec![("PPN - C", 0.0, 1)]),
        ("TX - X", "_X", vec![("PPN - X", 7.0, 0)]),
    ] {
        insert(
            ctx,
            "Item Tax Template",
            json!({"name": name, "title": name, "company": company, "disabled": 0}),
        )?;
        for (i, (account, rate, na)) in rows.into_iter().enumerate() {
            child(
                ctx,
                "Item Tax Template Detail",
                ("Item Tax Template", name, "taxes"),
                i + 1,
                json!({"tax_type": account, "tax_rate": rate, "not_applicable": na}),
            )?;
        }
    }
    child(
        ctx,
        "Item Tax",
        ("Item Group", "_Root", "taxes"),
        1,
        json!({"item_tax_template": "T10 - C"}),
    )?;

    // Item stok `_I`: satuan stok Nos, satuan jual Box (12 Nos)
    insert(
        ctx,
        "Item",
        json!({"name": "_I", "item_code": "_I", "item_name": "Barang I", "description": " Barang uji ",
            "item_group": "_G", "stock_uom": "Nos", "sales_uom": "Box", "purchase_uom": "Box",
            "is_stock_item": 1, "disabled": 0, "has_variants": 0, "lead_time_days": 3,
            "weight_per_unit": 0.5, "valuation_rate": 40.0}),
    )?;
    child(
        ctx,
        "UOM Conversion Detail",
        ("Item", "_I", "uoms"),
        1,
        json!({"uom": "Box", "conversion_factor": 12.0}),
    )?;
    child(
        ctx,
        "Item Default",
        ("Item", "_I", "item_defaults"),
        1,
        json!({"company": "_C", "default_warehouse": "Toko - C", "income_account": "Penjualan I - C",
            "selling_cost_center": "Toko CC - C"}),
    )?;
    for (i, (template, category, valid_from)) in [
        ("T10 - C", "", "2026-01-01"),
        ("T5 - C", "", "2026-06-01"),
        ("T0 - C", "Ekspor", "2026-01-01"),
        ("TX - X", "", "2026-01-01"),
    ]
    .into_iter()
    .enumerate()
    {
        child(
            ctx,
            "Item Tax",
            ("Item", "_I", "taxes"),
            i + 1,
            json!({"item_tax_template": template, "tax_category": category, "valid_from": valid_from}),
        )?;
    }
    child(
        ctx,
        "Item Customer Detail",
        ("Item", "_I", "customer_items"),
        1,
        json!({"customer_name": "_Cust", "ref_code": "CUST-I"}),
    )?;
    child(
        ctx,
        "Item Supplier",
        ("Item", "_I", "supplier_items"),
        1,
        json!({"supplier": "_Sup", "supplier_part_no": "SP-1"}),
    )?;

    // Item jasa `_S` (template pajak dari grup), item nonaktif, template varian, dan item habis masa pakai
    insert(
        ctx,
        "Item",
        json!({"name": "_S", "item_code": "_S", "item_name": "Jasa", "item_group": "_G", "stock_uom": "Jam",
            "is_stock_item": 0, "disabled": 0, "has_variants": 0}),
    )?;
    for (name, disabled, variants, eol) in [
        ("_Off", 1, 0, Value::Null),
        ("_Tpl", 0, 1, Value::Null),
        ("_Old", 0, 0, Value::from("2026-01-31")),
    ] {
        insert(
            ctx,
            "Item",
            json!({"name": name, "item_code": name, "item_name": name, "item_group": "_G",
                "stock_uom": "Nos", "is_stock_item": 1, "disabled": disabled, "has_variants": variants,
                "end_of_life": eol}),
        )?;
    }

    // Price List dan Item Price
    for (name, enabled) in [("Jual", 1), ("Mati", 0)] {
        insert(
            ctx,
            "Price List",
            json!({"name": name, "price_list_name": name, "currency": "IDR", "enabled": enabled,
                "selling": 1, "buying": 0, "price_not_uom_dependent": 0}),
        )?;
    }
    for (name, uom, customer, packing, rate, valid_upto) in [
        ("IP-A", "Nos", Value::Null, 0.0, 100.0, Value::Null),
        ("IP-B", "Box", Value::Null, 0.0, 1100.0, Value::Null),
        ("IP-C", "Nos", Value::from("_Cust"), 0.0, 90.0, Value::Null),
        ("IP-D", "Nos", Value::from("_Cust2"), 5.0, 80.0, Value::Null),
        (
            "IP-E",
            "Nos",
            Value::from("_Cust3"),
            0.0,
            50.0,
            Value::from("2026-01-31"),
        ),
    ] {
        insert(
            ctx,
            "Item Price",
            json!({"name": name, "item_code": "_I", "price_list": "Jual", "uom": uom, "customer": customer,
                "supplier": Value::Null, "batch_no": Value::Null, "packing_unit": packing,
                "price_list_rate": rate, "valid_from": "2026-01-01", "valid_upto": valid_upto,
                "currency": "IDR", "selling": 1}),
        )?;
    }
    for (from, to, value) in [("Gram", "Mg", 1000.0), ("Gram", "Kg", 0.001)] {
        insert(
            ctx,
            "UOM Conversion Factor",
            json!({"name": format!("{from}-{to}"), "category": "Massa", "from_uom": from, "to_uom": to,
                "value": value}),
        )?;
    }
    Ok(())
}

fn so_args(extra: Value) -> Value {
    let mut args = json!({"item_code": "_I", "company": "_C", "doctype": "Sales Order",
        "child_doctype": "Sales Order Item", "transaction_date": "2026-12-23", "currency": "IDR",
        "conversion_rate": 1.0, "price_list": "Jual", "qty": 2.0});
    if let (Some(map), Value::Object(extra)) = (args.as_object_mut(), extra) {
        map.extend(extra);
    }
    args
}

#[test]
fn basic_details_defaults_and_uom() -> Result<()> {
    setup!(ctx);
    let out = get_item_details(&mut ctx, &so_args(json!({"customer": "_Cust"})), None, true)?;
    assert_eq!(txt(&out, "item_name"), "Barang I");
    assert_eq!(txt(&out, "description"), "Barang uji");
    assert_eq!(txt(&out, "warehouse"), "Toko - C");
    assert_eq!(txt(&out, "income_account"), "Penjualan I - C");
    assert_eq!(txt(&out, "expense_account"), "HPP - C");
    // default grup/brand kosong: cost center jual item dipakai tanpa cek company
    assert_eq!(txt(&out, "cost_center"), "Toko CC - C");
    assert_eq!(txt(&out, "uom"), "Box");
    assert_eq!(num(&out, "conversion_factor"), 12.0);
    assert_eq!(num(&out, "stock_qty"), 24.0);
    assert_eq!(num(&out, "total_weight"), 12.0);
    assert_eq!(txt(&out, "customer_item_code"), "CUST-I");
    assert_eq!(txt(&out, "schedule_date"), "2026-12-26");
    assert_eq!(txt(&out, "lead_time_date"), "2026-12-26");
    assert_eq!(num(&out, "is_product_bundle"), 0.0);
    assert!(out.get("name").is_none() && out.get("doctype").is_none());

    // gudang dari set_warehouse; satuan baris yang diberikan dipakai apa adanya
    let args = so_args(json!({"uom": "Nos", "set_warehouse": "Jadi - C", "cost_center": "Lain - C"}));
    let out = get_item_details(&mut ctx, &args, None, true)?;
    assert_eq!(txt(&out, "warehouse"), "Jadi - C");
    assert_eq!(num(&out, "conversion_factor"), 1.0);
    assert_eq!(num(&out, "stock_qty"), 2.0);

    // pembelian: satuan beli, nomor part supplier, harga customer tidak dicari
    let args = json!({"item_code": "_I", "company": "_C", "doctype": "Purchase Order", "supplier": "_Sup",
        "customer": "_Cust", "qty": 1});
    let out = get_item_details(&mut ctx, &args, None, true)?;
    assert_eq!(txt(&out, "uom"), "Box");
    assert_eq!(txt(&out, "supplier_part_no"), "SP-1");
    assert!(out.get("customer_item_code").is_none());

    // item jasa: akun biaya jasa company, tanpa gudang default item
    let args = json!({"item_code": "_S", "company": "_C", "doctype": "Sales Invoice", "customer": "_Cust"});
    let out = get_item_details(&mut ctx, &args, None, true)?;
    assert_eq!(txt(&out, "expense_account"), "HPP - C");
    assert_eq!(txt(&out, "income_account"), "Penjualan - C");
    assert_eq!(txt(&out, "cost_center"), "Utama - C");
    assert!(out.get("tax_withholding_category").is_some_and(Value::is_null));
    let args = json!({"item_code": "_S", "company": "_C", "doctype": "Purchase Invoice", "supplier": "_Sup"});
    let out = get_item_details(&mut ctx, &args, None, true)?;
    assert_eq!(txt(&out, "expense_account"), "Jasa - C");
    Ok(())
}

#[test]
fn conversion_factors() -> Result<()> {
    setup!(ctx);
    assert_eq!(get_conversion_factor(&mut ctx, "_I", "Box", true)?, 12.0);
    assert_eq!(get_conversion_factor(&mut ctx, "_I", "Nos", true)?, 1.0);
    assert_eq!(
        message(get_conversion_factor(&mut ctx, "_I", "Pallet", true)),
        "UOM Pallet has no conversion factor in Item _I."
    );
    assert_eq!(get_conversion_factor(&mut ctx, "_S", "Hari", true)?, 1.0);
    assert_eq!(get_uom_conv_factor(&mut ctx, "Gram", "Mg")?, Some(1000.0));
    assert_eq!(get_uom_conv_factor(&mut ctx, "Mg", "Gram")?, Some(0.001));
    assert_eq!(get_uom_conv_factor(&mut ctx, "Kg", "Mg")?, Some(1_000_000.0));
    assert_eq!(get_uom_conv_factor(&mut ctx, "Mg", "Kg")?, Some(0.000_001));
    assert_eq!(get_uom_conv_factor(&mut ctx, "Liter", "Mg")?, None);
    Ok(())
}

#[test]
fn item_tax_template_and_rates() -> Result<()> {
    setup!(ctx);
    // baris berlaku terbaru per kategori; akun milik company lain diabaikan
    let out = get_item_details(&mut ctx, &so_args(json!({})), None, true)?;
    assert_eq!(txt(&out, "item_tax_template"), "T5 - C");
    assert_eq!(txt(&out, "item_tax_rate"), r#"{"PPN - C": 5.0}"#);

    // template terpasang yang sudah digantikan baris lebih baru ikut diganti
    let out = get_item_details(
        &mut ctx,
        &so_args(json!({"item_tax_template": "T10 - C"})),
        None,
        true,
    )?;
    assert_eq!(txt(&out, "item_tax_template"), "T5 - C");
    // kategori tanpa baris: template terpasang dipertahankan bila termasuk baris yang berlaku
    let args = so_args(json!({"tax_category": "Lain", "item_tax_template": "T0 - C"}));
    let out = get_item_details(&mut ctx, &args, None, true)?;
    assert_eq!(txt(&out, "item_tax_template"), "T0 - C");
    let out = get_item_details(&mut ctx, &so_args(json!({"tax_category": "Lain"})), None, true)?;
    assert!(out.get("item_tax_template").is_none());
    assert_eq!(txt(&out, "item_tax_rate"), "{}");

    // kategori pajak: akun tidak berlaku
    let out = get_item_details(&mut ctx, &so_args(json!({"tax_category": "Ekspor"})), None, true)?;
    assert_eq!(txt(&out, "item_tax_template"), "T0 - C");
    assert_eq!(txt(&out, "item_tax_rate"), r#"{"PPN - C": "N/A"}"#);

    // sebelum T5 berlaku; baris pajak dokumen ikut di peta
    let doc = json!({"doctype": "Sales Order", "company": "_C", "transaction_date": "2026-03-01",
        "taxes": [{"account_head": "Ongkir - C", "rate": 2}, {"account_head": "PPN - C", "rate": 11,
        "set_by_item_tax_template": 1}]});
    let out = get_item_details(&mut ctx, &so_args(json!({})), Some(&doc), true)?;
    assert_eq!(txt(&out, "item_tax_template"), "T10 - C");
    assert_eq!(
        txt(&out, "item_tax_rate"),
        r#"{"Ongkir - C": 2, "PPN - C": 10.0}"#
    );

    // item tanpa baris pajak: dari Item Group induk
    let out = get_item_details(&mut ctx, &so_args(json!({"item_code": "_S"})), None, true)?;
    assert_eq!(txt(&out, "item_tax_template"), "T10 - C");
    assert_eq!(num(&out, "valuation_rate"), 0.0);
    Ok(())
}

#[test]
fn price_list_rates() -> Result<()> {
    setup!(ctx);
    let rate = |ctx: &mut Ctx<'_>, extra: Value| -> Result<f64> {
        Ok(num(
            &get_item_details(ctx, &so_args(extra), None, true)?,
            "price_list_rate",
        ))
    };
    // harga umum dalam satuan baris (Box)
    assert_eq!(rate(&mut ctx, json!({}))?, 1100.0);
    // harga customer dalam satuan stok mengalahkan harga umum satuan baris: 90 x 12
    assert_eq!(rate(&mut ctx, json!({"customer": "_Cust"}))?, 1080.0);
    // packing unit 5 tidak cocok untuk 24 Nos: kembali ke harga umum
    assert_eq!(rate(&mut ctx, json!({"customer": "_Cust2"}))?, 1100.0);
    assert_eq!(
        rate(&mut ctx, json!({"customer": "_Cust2", "uom": "Nos", "qty": 5}))?,
        80.0
    );
    // harga customer yang sudah kedaluwarsa tidak dipakai
    assert_eq!(
        rate(&mut ctx, json!({"customer": "_Cust3", "uom": "Nos"}))?,
        100.0
    );
    // qty 0: harga yang cocok tidak dipilih (`item_price_data = 0` di Python)
    assert_eq!(rate(&mut ctx, json!({"uom": "Box", "qty": 0}))?, 0.0);
    // satuan tanpa harga sendiri: harga satuan stok x faktor
    assert_eq!(
        rate(&mut ctx, json!({"uom": "Pak", "conversion_factor": 6}))?,
        600.0
    );
    // dokumen USD: harga IDR dibagi kurs dokumen
    let out = get_item_details(
        &mut ctx,
        &so_args(json!({"currency": "USD", "conversion_rate": 16000.0})),
        None,
        true,
    )?;
    assert_eq!(num(&out, "price_list_rate"), 1100.0 / 16000.0);
    // kurs dokumen 1 untuk mata uang asing diambil dari Currency Exchange
    let out = get_item_details(&mut ctx, &so_args(json!({"currency": "USD"})), None, true)?;
    assert_eq!(num(&out, "price_list_rate"), 1100.0 / 16000.0);
    assert_eq!(
        message(get_item_details(
            &mut ctx,
            &so_args(json!({"currency": "USD", "conversion_rate": 0})),
            None,
            true
        )),
        "Exchange Rate is mandatory. Maybe Currency Exchange record is not created for USD to IDR."
    );
    assert_eq!(
        message(get_item_details(
            &mut ctx,
            &so_args(json!({"price_list": "Mati"})),
            None,
            true
        )),
        "Price List Mati is disabled or does not exist"
    );
    Ok(())
}

#[test]
fn stock_valuation_and_validation() -> Result<()> {
    setup!(ctx);
    let out = get_item_details(&mut ctx, &so_args(json!({})), None, true)?;
    assert_eq!(num(&out, "actual_qty"), 10.0);
    assert_eq!(num(&out, "projected_qty"), 8.0);
    assert_eq!(num(&out, "reserved_qty"), 2.0);
    assert_eq!(num(&out, "company_total_stock"), 15.0);
    assert_eq!(num(&out, "valuation_rate"), 50.0);

    // gudang grup: stok turunan dijumlahkan, valuasi 0
    let out = get_item_details(
        &mut ctx,
        &so_args(json!({"set_warehouse": "Semua Gudang - C"})),
        None,
        true,
    )?;
    assert_eq!(num(&out, "actual_qty"), 15.0);
    assert_eq!(num(&out, "valuation_rate"), 0.0);

    let check = |ctx: &mut Ctx<'_>, args: Value| message(get_item_details(ctx, &args, None, true));
    assert_eq!(
        check(&mut ctx, json!({"item_code": "_I", "doctype": "Sales Order"})),
        "Please specify Company"
    );
    assert_eq!(
        check(&mut ctx, so_args(json!({"item_code": "_Off"}))),
        "Item _Off is disabled"
    );
    assert_eq!(
        check(&mut ctx, so_args(json!({"item_code": "_Tpl"}))),
        "Item _Tpl is a template, please select one of its variants"
    );
    assert_eq!(
        check(&mut ctx, so_args(json!({"item_code": "_Old"}))),
        "Item _Old has reached its end of life on 31-01-2026"
    );
    assert_eq!(
        check(
            &mut ctx,
            so_args(json!({"doctype": "Purchase Order", "is_subcontracted": 1}))
        ),
        "Item _I must be a Non-Stock Item"
    );
    Ok(())
}
