//! Query pencarian Link `erpnext.controllers.queries.*` (TRX-09-005) lewat `/api/method` dan `search_link`.
//! DocType milik modul yang bukan dependensi (CRM, Selling, Stock, dst.) diganti DocType uji kecil.

use erp_transactions::queries::PREFIX;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::search::{SearchArgs, search_link};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, method, single, test_store};

const QUERIES: [&str; 28] = [
    "employee_query",
    "lead_query",
    "tax_account_query",
    "party_query",
    "item_query",
    "subcontracted_item_query",
    "bom",
    "get_project_name",
    "get_delivery_notes_to_be_billed",
    "get_delivery_notes_to_be_received",
    "get_batch_no",
    "get_account_list",
    "get_blanket_orders",
    "get_income_account",
    "get_filtered_dimensions",
    "get_expense_account",
    "warehouse_query",
    "get_batch_numbers",
    "item_manufacturer_query",
    "get_purchase_receipts",
    "get_purchase_invoices",
    "get_doctypes_for_closing",
    "get_tax_template",
    "get_payment_terms_for_references",
    "get_filtered_child_rows",
    "get_item_uom_query",
    "get_warehouse_address",
    "get_party_advance_accounts",
];

/// DocType uji: `(nama, child table, fields "nama:tipe")`.
const DOCTYPES: &[(&str, bool, &str)] = &[
    ("Lead", false, "lead_name:Data company_name:Data status:Data"),
    ("BOM", false, "item:Data is_active:Check"),
    (
        "Project",
        false,
        "project_name:Data status:Data customer:Data company:Data",
    ),
    (
        "Delivery Note",
        false,
        "customer:Data posting_date:Date company:Data status:Data is_return:Check per_billed:Percent \
         grand_total:Currency return_against:Data is_internal_customer:Check represents_company:Data",
    ),
    (
        "Delivery Note Item",
        true,
        "item_code:Data qty:Float received_qty:Float returned_qty:Float conversion_factor:Float closed:Check \
         stock_qty:Float target_warehouse:Data",
    ),
    (
        "Packed Item",
        true,
        "parent_detail_docname:Data qty:Float received_qty:Float target_warehouse:Data",
    ),
    ("Purchase Receipt", false, "supplier:Data"),
    ("Purchase Receipt Item", true, "item_code:Data"),
    ("Purchase Invoice", false, "supplier:Data"),
    ("Purchase Invoice Item", true, "item_code:Data"),
    ("Sales Invoice", false, "customer:Data"),
    ("Sales Invoice Item", true, "item_code:Data"),
    ("Payment Schedule", true, "payment_term:Data"),
    (
        "Blanket Order",
        false,
        "blanket_order_type:Data customer:Data supplier:Data company:Data status:Data currency:Data to_date:Date",
    ),
    ("Blanket Order Item", true, "item_code:Data closed:Check"),
    (
        "Party Specific Item",
        false,
        "party_type:Data party:Data restrict_based_on:Data based_on_value:Data",
    ),
];

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    erp_party::register(&mut reg)?;
    for (name, table, fields) in DOCTYPES {
        let fields: Vec<String> = fields
            .split_whitespace()
            .filter_map(|f| f.split_once(':'))
            .map(|(f, t)| format!(r#"{{"fieldname": "{f}", "fieldtype": "{t}"}}"#))
            .collect();
        let search = if *name == "Project" { "project_name" } else { "" };
        let json = format!(
            r#"{{"name": "{name}", "module": "Test", "autoname": "Prompt", "istable": {},
                "search_fields": "{search}", "fields": [{}]}}"#,
            i64::from(*table),
            fields.join(", ")
        );
        reg.load_json(&[&json])?;
    }
    erp_transactions::register(&mut reg);
    Ok(reg)
}

fn insert(ctx: &mut Ctx<'_>, doctype: &str, v: Value) -> Result<()> {
    let mut row: Row = v.as_object().cloned().unwrap_or_default();
    row.entry("docstatus").or_insert(Value::from(0));
    row.entry("idx").or_insert(Value::from(0));
    ctx.store.insert(doctype, row)
}

/// Baris child `doctype` milik `(parenttype, parent, parentfield)`.
fn child(ctx: &mut Ctx<'_>, doctype: &str, of: (&str, &str, &str), name: &str, v: Value) -> Result<()> {
    let mut row: Row = v.as_object().cloned().unwrap_or_default();
    for (key, value) in [
        ("name", name),
        ("parenttype", of.0),
        ("parent", of.1),
        ("parentfield", of.2),
    ] {
        row.insert(key.to_string(), Value::from(value));
    }
    row.entry("idx").or_insert(Value::from(1));
    insert(ctx, doctype, Value::Object(row))
}

fn call(ctx: &mut Ctx<'_>, query: &str, doctype: &str, txt: &str, filters: Value) -> Result<Vec<Value>> {
    let args = json!({"doctype": doctype, "txt": txt, "searchfield": "name", "start": 0, "page_len": 20,
        "filters": filters});
    let args: Row = args.as_object().cloned().unwrap_or_default();
    let out = method::execute(ctx, &format!("{PREFIX}{query}"), "GET", args)?;
    Ok(out.as_array().cloned().unwrap_or_default())
}

/// Kolom pertama tiap baris.
fn names(rows: &[Value]) -> Vec<String> {
    rows.iter()
        .filter_map(|r| r[0].as_str().map(str::to_string))
        .collect()
}

fn sorted(rows: &[Value]) -> Vec<String> {
    let mut out = names(rows);
    out.sort();
    out
}

fn accounts(ctx: &mut Ctx<'_>) -> Result<()> {
    for (name, report, kind, root, group) in [
        ("A-Pend", "Profit and Loss", "Income Account", "Income", 0),
        ("A-Beban", "Profit and Loss", "Expense Account", "Expense", 0),
        ("A-Aset", "Balance Sheet", "Fixed Asset", "Asset", 0),
        ("A-Grup", "Profit and Loss", "", "Income", 1),
        ("A-PPN", "Balance Sheet", "Tax", "Liability", 0),
        ("A-UangMuka", "Balance Sheet", "Receivable", "Liability", 0),
    ] {
        insert(
            ctx,
            "Account",
            json!({"name": name, "account_name": name, "company": "_C", "report_type": report,
                "account_type": kind, "root_type": root, "is_group": group, "disabled": 0,
                "account_currency": "IDR"}),
        )?;
    }
    Ok(())
}

fn items(ctx: &mut Ctx<'_>) -> Result<()> {
    insert(
        ctx,
        "Item Group",
        json!({"name": "G", "item_group_name": "G", "is_group": 0, "lft": 1, "rgt": 2}),
    )?;
    for (name, label, extra) in [
        ("I1", "Baut Besar", json!({})),
        ("I2", "Baut Mati", json!({"disabled": 1})),
        ("I3", "Baut Lama", json!({"end_of_life": "2026-01-01"})),
        ("I4", "Baut Varian", json!({"has_variants": 1})),
        (
            "I5",
            "Baut Sub",
            json!({"is_stock_item": 1, "is_sub_contracted_item": 1, "default_bom": "BOM-I5"}),
        ),
    ] {
        let mut item = json!({"name": name, "item_code": name, "item_name": label, "item_group": "G",
            "stock_uom": "Nos", "disabled": 0, "has_variants": 0,
            "description": "Baut baja galvanis ukuran dua belas milimeter untuk rangka"});
        if let (Some(item), Some(extra)) = (item.as_object_mut(), extra.as_object()) {
            item.extend(extra.clone());
        }
        insert(ctx, "Item", item)?;
    }
    child(
        ctx,
        "Item Barcode",
        ("Item", "I1", "barcodes"),
        "bc1",
        json!({"barcode": "899001"}),
    )?;
    child(
        ctx,
        "UOM Conversion Detail",
        ("Item", "I1", "uoms"),
        "uom1",
        json!({"uom": "Box", "conversion_factor": 12.0}),
    )?;
    insert(
        ctx,
        "Item Manufacturer",
        json!({"name": "IM1", "item_code": "I1", "manufacturer": "Acme", "manufacturer_part_no": "X1"}),
    )?;
    for uom in ["Nos", "Box"] {
        insert(ctx, "UOM", json!({"name": uom, "uom_name": uom, "enabled": 1}))?;
    }
    insert(
        ctx,
        "Item Tax Template",
        json!({"name": "PPN-T", "title": "PPN-T", "company": "_C", "disabled": 0}),
    )
}

fn stock(ctx: &mut Ctx<'_>) -> Result<()> {
    for name in ["W1", "W2"] {
        insert(
            ctx,
            "Warehouse",
            json!({"name": name, "warehouse_name": name, "company": "_C", "is_group": 0, "disabled": 0}),
        )?;
    }
    insert(
        ctx,
        "Bin",
        json!({"name": "BIN1", "item_code": "I1", "warehouse": "W1", "actual_qty": 7.0}),
    )?;
    for (name, expiry, qty) in [("LOT1", "2027-01-01", 5.0), ("LOT2", "2026-01-01", 3.0)] {
        insert(
            ctx,
            "Batch",
            json!({"name": name, "batch_id": name, "item": "I1", "disabled": 0, "expiry_date": expiry}),
        )?;
        insert(
            ctx,
            "Stock Ledger Entry",
            json!({"name": format!("SLE-{name}"), "item_code": "I1", "warehouse": "W1", "batch_no": name,
                "actual_qty": qty, "is_cancelled": 0, "docstatus": 1,
                "posting_datetime": "2026-05-01 10:00:00"}),
        )?;
    }
    insert(
        ctx,
        "Address",
        json!({"name": "ADDR-1", "address_title": "Gudang", "address_type": "Office",
            "address_line1": "Jl. A", "city": "Jakarta", "disabled": 0}),
    )?;
    child(
        ctx,
        "Dynamic Link",
        ("Address", "ADDR-1", "links"),
        "dl1",
        json!({"link_doctype": "Warehouse", "link_name": "W1"}),
    )
}

fn parties(ctx: &mut Ctx<'_>) -> Result<()> {
    for (name, label, restrict) in [("C1", "Andi", 0), ("C2", "Beta Andika", 1)] {
        insert(
            ctx,
            "Customer",
            json!({"name": name, "customer_name": label, "disabled": 0, "restrict_to_companies": restrict}),
        )?;
    }
    child(
        ctx,
        "Company Restriction",
        ("Customer", "C2", "allowed_companies"),
        "cr1",
        json!({"company": "_Lain"}),
    )?;
    for (name, label, status) in [
        ("E1", "Budi Santoso", "Active"),
        ("E2", "Santi Budiman", "Active"),
        ("E3", "Budi Lama", "Left"),
    ] {
        insert(
            ctx,
            "Employee",
            json!({"name": name, "employee_name": label, "status": status}),
        )?;
    }
    for (name, status) in [("L1", "Open"), ("L2", "Converted")] {
        insert(
            ctx,
            "Lead",
            json!({"name": name, "lead_name": "Citra", "status": status}),
        )?;
    }
    insert(
        ctx,
        "Party Specific Item",
        json!({"name": "PSI1", "party_type": "Customer", "party": "C1", "restrict_based_on": "Item",
            "based_on_value": "I5"}),
    )
}

fn documents(ctx: &mut Ctx<'_>) -> Result<()> {
    for (name, active) in [("B1", 1), ("B2", 0)] {
        insert(
            ctx,
            "BOM",
            json!({"name": name, "item": "I1", "is_active": active, "docstatus": 1}),
        )?;
    }
    for (name, label, status, customer) in [
        ("P1", "Proyek Baru", "Open", "C1"),
        ("P2", "Proyek Selesai", "Completed", "C1"),
        ("P3", "Renovasi Proyek", "Open", ""),
    ] {
        insert(
            ctx,
            "Project",
            json!({"name": name, "project_name": label, "status": status, "customer": customer,
                "company": "_C"}),
        )?;
    }
    for (name, billed, internal) in [("DN1", 0.0, 0), ("DN2", 100.0, 0), ("DN3", 0.0, 1)] {
        insert(
            ctx,
            "Delivery Note",
            json!({"name": name, "docstatus": 1, "status": "To Bill", "is_return": 0, "per_billed": billed,
                "grand_total": 100.0, "is_internal_customer": internal, "represents_company": "_C",
                "company": "_Lain"}),
        )?;
    }
    child(
        ctx,
        "Delivery Note Item",
        ("Delivery Note", "DN3", "items"),
        "dni1",
        json!({"docstatus": 1, "qty": 2.0, "received_qty": 0.0, "returned_qty": 0.0,
            "conversion_factor": 1.0, "closed": 0}),
    )?;
    for (parent, child_doctype) in [
        ("Purchase Receipt", "Purchase Receipt Item"),
        ("Purchase Invoice", "Purchase Invoice Item"),
    ] {
        let name = format!("{parent} 1");
        insert(ctx, parent, json!({"name": name, "docstatus": 1}))?;
        child(
            ctx,
            child_doctype,
            (parent, &name, "items"),
            &format!("{name}-a"),
            json!({"item_code": "I1"}),
        )?;
    }
    insert(ctx, "Sales Invoice", json!({"name": "SI-1"}))?;
    child(
        ctx,
        "Sales Invoice Item",
        ("Sales Invoice", "SI-1", "items"),
        "sii1",
        json!({"item_code": "I1"}),
    )?;
    child(
        ctx,
        "Payment Schedule",
        ("Sales Invoice", "SI-1", "payment_schedule"),
        "ps1",
        json!({"payment_term": "T30"}),
    )?;
    insert(
        ctx,
        "Blanket Order",
        json!({"name": "BO-1", "docstatus": 1, "blanket_order_type": "Selling", "customer": "C1",
            "company": "_C", "status": "Open", "to_date": "2027-12-31"}),
    )?;
    child(
        ctx,
        "Blanket Order Item",
        ("Blanket Order", "BO-1", "items"),
        "boi1",
        json!({"item_code": "I1", "closed": 0}),
    )?;
    insert(
        ctx,
        "Accounting Dimension Filter",
        json!({"name": "ADF1", "accounting_dimension": "Project", "fieldname": "project",
            "allow_or_restrict": "Allow", "disabled": 0}),
    )?;
    child(
        ctx,
        "Applicable On Account",
        ("Accounting Dimension Filter", "ADF1", "accounts"),
        "aoa1",
        json!({"applicable_on_account": "A-Pend"}),
    )?;
    child(
        ctx,
        "Allowed Dimension",
        ("Accounting Dimension Filter", "ADF1", "dimensions"),
        "ad1",
        json!({"dimension_value": "P1"}),
    )
}

#[test]
fn search_queries() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = || {
        NaiveDate::from_ymd_opt(2026, 12, 23)
            .and_then(|d| d.and_hms_opt(8, 0, 0))
            .unwrap_or_default()
    };
    insert(
        &mut ctx,
        "Company",
        json!({"name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR"}),
    )?;
    accounts(&mut ctx)?;
    items(&mut ctx)?;
    stock(&mut ctx)?;
    parties(&mut ctx)?;
    documents(&mut ctx)?;

    for query in QUERIES {
        assert!(
            reg.method(&format!("{PREFIX}{query}")).is_some(),
            "{query} belum terdaftar"
        );
    }

    // pihak dan karyawan: urut posisi teks yang diketik
    let found = call(&mut ctx, "employee_query", "Employee", "budi", Value::Null)?;
    assert_eq!(names(&found), ["E1", "E2"]);
    let found = call(&mut ctx, "lead_query", "Lead", "citra", Value::Null)?;
    assert_eq!(names(&found), ["L1"]);
    let found = call(&mut ctx, "party_query", "Customer", "and", Value::Null)?;
    assert_eq!(names(&found), ["C1", "C2"]);
    let found = call(
        &mut ctx,
        "party_query",
        "Customer",
        "and",
        json!({"company": "_C"}),
    )?;
    assert_eq!(names(&found), ["C1"]);
    assert!(call(&mut ctx, "party_query", "Employee", "", Value::Null).is_err());

    // item: nonaktif, kedaluwarsa, dan template disaring; barcode ikut dicari
    let found = call(&mut ctx, "item_query", "Item", "baut", Value::Null)?;
    assert!(
        names(&found).starts_with(&["I1".to_string(), "I5".to_string()]),
        "{found:?}"
    );
    assert_eq!(sorted(&found), ["I1", "I5"]);
    let description = found[0].as_array().and_then(|r| r.last()).and_then(Value::as_str);
    assert_eq!(description, Some("Baut baja galvanis ukuran dua belas mili..."));
    let found = call(&mut ctx, "item_query", "Item", "89900", Value::Null)?;
    assert_eq!(names(&found), ["I1"]);
    let found = call(&mut ctx, "item_query", "Item", "", json!({"customer": "C1"}))?;
    assert_eq!(names(&found), ["I5"]);
    let found = call(&mut ctx, "subcontracted_item_query", "Item", "", Value::Null)?;
    assert_eq!(names(&found), ["I5"]);
    let found = call(
        &mut ctx,
        "item_manufacturer_query",
        "Item Manufacturer",
        "",
        json!({"item_code": "I1"}),
    )?;
    assert_eq!(found, [json!(["Acme", "X1"])]);

    // akun
    let company = json!({"company": "_C"});
    let found = call(&mut ctx, "get_income_account", "Account", "", company.clone())?;
    assert_eq!(names(&found), ["A-Beban", "A-Pend"]);
    let found = call(&mut ctx, "get_expense_account", "Account", "", company.clone())?;
    assert_eq!(sorted(&found), ["A-Aset", "A-Beban", "A-Pend"]);
    let taxes = json!({"company": "_C", "account_type": ["Tax"]});
    let found = call(&mut ctx, "tax_account_query", "Account", "", taxes)?;
    assert_eq!(names(&found), ["A-PPN"]);
    let none = json!({"company": "_C", "account_type": ["Chargeable"]});
    let found = call(&mut ctx, "tax_account_query", "Account", "", none)?;
    assert_eq!(found.len(), 5, "tanpa tipe cocok: semua akun bukan grup");
    let found = call(&mut ctx, "get_account_list", "Account", "a-p", company.clone())?;
    assert_eq!(sorted(&found), ["A-PPN", "A-Pend"]);
    let advance = json!({"party_type": "Customer", "company": "_C"});
    let found = call(&mut ctx, "get_party_advance_accounts", "Account", "", advance)?;
    assert_eq!(names(&found), ["A-UangMuka"]);

    // dokumen
    let found = call(&mut ctx, "bom", "BOM", "", Value::Null)?;
    assert_eq!(names(&found), ["B1"]);
    let found = call(
        &mut ctx,
        "get_project_name",
        "Project",
        "",
        json!({"customer": "C1"}),
    )?;
    assert_eq!(names(&found), ["P1", "P3"]);
    let found = call(&mut ctx, "get_project_name", "Project", "proyek", Value::Null)?;
    assert_eq!(names(&found), ["P1", "P3"]);
    let found = call(
        &mut ctx,
        "get_delivery_notes_to_be_billed",
        "Delivery Note",
        "",
        Value::Null,
    )?;
    assert_eq!(names(&found), ["DN1", "DN3"]);
    let found = call(
        &mut ctx,
        "get_delivery_notes_to_be_received",
        "Delivery Note",
        "",
        company.clone(),
    )?;
    assert_eq!(names(&found), ["DN3"]);
    for (query, doctype) in [
        ("get_purchase_receipts", "Purchase Receipt"),
        ("get_purchase_invoices", "Purchase Invoice"),
    ] {
        let found = call(&mut ctx, query, doctype, "", json!({"item_code": "I1"}))?;
        assert_eq!(names(&found), [format!("{doctype} 1")]);
        let found = call(&mut ctx, query, doctype, "", json!({"item_code": "I5"}))?;
        assert!(found.is_empty(), "{query}: {found:?}");
    }
    let found = call(
        &mut ctx,
        "get_doctypes_for_closing",
        "DocType",
        "invoice",
        Value::Null,
    )?;
    assert_eq!(
        names(&found),
        ["Sales Invoice", "Purchase Invoice", "Invoice Discounting"]
    );
    let found = call(
        &mut ctx,
        "get_payment_terms_for_references",
        "Payment Schedule",
        "",
        json!({"reference": "SI-1"}),
    )?;
    assert_eq!(found, [json!(["T30"])]);
    let found = call(
        &mut ctx,
        "get_filtered_child_rows",
        "Sales Invoice Item",
        "",
        json!({"parent": "SI-1"}),
    )?;
    assert_eq!(found, [json!(["#1, I1"])]);
    let order = json!({"blanket_order_type": "Selling", "party": "C1", "company": "_C", "item": "I1"});
    let found = call(&mut ctx, "get_blanket_orders", "Blanket Order", "", order)?;
    assert_eq!(names(&found), ["BO-1"]);
    let dimension = json!({"dimension": "project", "account": "A-Pend", "company": "_C"});
    let found = call(&mut ctx, "get_filtered_dimensions", "Project", "", dimension)?;
    assert_eq!(names(&found), ["P1"]);
    let found = call(
        &mut ctx,
        "get_tax_template",
        "Item Tax Template",
        "",
        json!({"item_code": "I1", "company": "_C"}),
    )?;
    assert_eq!(names(&found), ["PPN-T"]);

    // stok
    let found = call(
        &mut ctx,
        "warehouse_query",
        "Warehouse",
        "",
        json!([["Bin", "item_code", "=", "I1"]]),
    )?;
    assert_eq!(
        found,
        [
            json!(["W1", "Actual Qty : 7.00"]),
            json!(["W2", "Actual Qty : 0"])
        ]
    );
    let found = call(&mut ctx, "get_batch_no", "Batch", "", json!({"item_code": "I1"}))?;
    assert_eq!(names(&found), ["LOT1"]);
    assert_eq!(found[0][2], json!(5.0));
    assert_eq!(found[0][4], json!("EXP-2027-01-01"));
    let found = call(
        &mut ctx,
        "get_batch_numbers",
        "Batch",
        "lot",
        json!({"item": "I1"}),
    )?;
    assert_eq!(names(&found), ["LOT1"]);
    let found = call(
        &mut ctx,
        "get_warehouse_address",
        "Address",
        "",
        json!({"warehouse": "W1"}),
    )?;
    assert_eq!(names(&found), ["ADDR-1"]);
    let found = call(
        &mut ctx,
        "get_item_uom_query",
        "UOM",
        "",
        json!({"item_code": "I1"}),
    )?;
    assert_eq!(sorted(&found), ["Box", "Nos"]);
    single::set_value(
        &mut ctx,
        "Stock Settings",
        &[("allow_uom_with_conversion_rate_defined_in_item", json!(1))],
    )?;
    let found = call(
        &mut ctx,
        "get_item_uom_query",
        "UOM",
        "",
        json!({"item_code": "I1"}),
    )?;
    assert_eq!(found, [json!(["Nos", 1.0]), json!(["Box", 12.0])]);

    // lewat field Link di desk
    let results = search_link(
        &mut ctx,
        SearchArgs {
            doctype: "Customer".to_string(),
            txt: "and".to_string(),
            query: Some(format!("{PREFIX}party_query")),
            ..SearchArgs::default()
        },
    )?;
    let values: Vec<&str> = results.iter().map(|r| r.value.as_str()).collect();
    assert_eq!(values, ["C1", "C2"]);
    let mut args = Row::new();
    args.insert("doctype".into(), Value::from("Customer"));
    args.insert("searchfield".into(), Value::from("name; drop"));
    let path = format!("{PREFIX}party_query");
    assert!(method::execute(&mut ctx, &path, "GET", args).is_err());

    // tanpa role: get_list menolak. Item tetap bisa dipilih karena Desk User punya izin `select`.
    insert(
        &mut ctx,
        "User",
        json!({"name": "tamu@x.com", "email": "tamu@x.com", "first_name": "Tamu", "enabled": 1,
            "user_type": "System User"}),
    )?;
    ctx.user = "tamu@x.com".to_string();
    for (query, doctype) in [("party_query", "Customer"), ("bom", "BOM")] {
        assert!(
            call(&mut ctx, query, doctype, "", Value::Null).is_err(),
            "{query}"
        );
    }
    assert!(call(&mut ctx, "item_query", "Item", "", Value::Null).is_ok());
    Ok(())
}
