//! Mapper invoice (ACC-06-002, 06-006 sampai 06-009): draft Delivery Note, Maintenance Schedule, Purchase
//! Receipt, Stock Entry, dan dokumen antar company. Hasilnya draft (belum disimpan), seperti `get_mapped_doc`:
//! field bernama sama disalin bila tidak `no_copy`.
//!
//! Belum: alamat/kontak antar company, `set_missing_values` dokumen tujuan (dijalankan saat disimpan), retur
//! yang mengurangi sisa Purchase Receipt, dan penggabungan ke `target_doc` yang sudah ada.

use frappe_core::meta::serde_json::{Map, Value, json};
use frappe_core::method::Method;
use frappe_core::store::Row;
use frappe_core::{Ctx, Perm, Registry, Result};

use crate::common::{float, json as number, require, row_of, text, throw};

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)))
}

/// Dokumen beserta baris anaknya.
struct Source {
    head: Row,
    tables: Vec<(String, Vec<Row>)>,
}

impl Source {
    fn load(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Source> {
        require(ctx, doctype, Perm::Read, name)?;
        let head = row_of(ctx, doctype, name)?;
        if head.is_empty() {
            return throw(format!("{doctype} {name} not found"));
        }
        let fields: Vec<(String, String)> = ctx
            .doctype(doctype)?
            .fields
            .iter()
            .filter(|f| {
                let kind = format!("{:?}", f.fieldtype);
                kind == "Table" || kind == "TableMultiSelect"
            })
            .filter_map(|f| f.options.clone().map(|o| (f.fieldname.clone(), o)))
            .collect();
        let mut tables = Vec::new();
        for (field, child) in fields {
            if !ctx.registry.has(&child) {
                continue;
            }
            let filters = [
                ("parent", Value::from(name)),
                ("parentfield", Value::from(field.as_str())),
            ];
            let mut rows = ctx.store.find(&child, &filters)?;
            rows.sort_by_key(|r| r.get("idx").map_or(0, |v| frappe_core::num::cint(v, 0)));
            tables.push((field, rows));
        }
        Ok(Source { head, tables })
    }

    fn submitted(&self) -> Result<()> {
        if num(&self.head, "docstatus") != 1.0 {
            return throw("Cannot map because following condition fails: docstatus=1");
        }
        Ok(())
    }

    fn rows(&self, field: &str) -> &[Row] {
        self.tables
            .iter()
            .find(|(name, _)| name == field)
            .map_or(&[], |(_, rows)| rows.as_slice())
    }
}

/// Salin field bernama sama yang ada di DocType tujuan.
fn map_fields(ctx: &Ctx<'_>, target: &str, source: &Row, skip: &[&str]) -> Result<Map<String, Value>> {
    let mut out = Map::new();
    for field in &ctx.doctype(target)?.fields {
        let name = field.fieldname.as_str();
        if name.is_empty() || field.no_copy || skip.contains(&name) {
            continue;
        }
        if let Some(value) = source.get(name).filter(|v| !v.is_null() && !v.is_array()) {
            out.insert(name.to_string(), value.clone());
        }
    }
    out.insert("doctype".into(), Value::from(target));
    Ok(out)
}

fn copy_table(ctx: &Ctx<'_>, source: &Source, field: &str, target: &str) -> Result<Vec<Value>> {
    source
        .rows(field)
        .iter()
        .map(|r| Ok(Value::Object(map_fields(ctx, target, r, &[])?)))
        .collect()
}

fn put(line: &mut Map<String, Value>, key: &str, source: &Row, from: &str) {
    if let Some(value) = source.get(from).filter(|v| !v.is_null()) {
        line.insert(key.to_string(), value.clone());
    }
}

/// `make_delivery_note` Sales Invoice.
pub fn make_delivery_note(ctx: &mut Ctx<'_>, name: &str) -> Result<Value> {
    let source = Source::load(ctx, "Sales Invoice", name)?;
    source.submitted()?;
    if num(&source.head, "is_debit_note") != 0.0 {
        return throw("Cannot map because following condition fails: is_debit_note=0");
    }
    let mut doc = map_fields(ctx, "Delivery Note", &source.head, &["naming_series", "status"])?;
    let mut items = Vec::new();
    for row in source.rows("items") {
        let qty = num(row, "qty") - num(row, "delivered_qty");
        if num(row, "delivered_by_supplier") == 1.0
            || !text(row, "scio_detail").is_empty()
            || !text(row, "dn_detail").is_empty()
            || qty <= 0.0
        {
            continue;
        }
        let mut line = map_fields(ctx, "Delivery Note Item", row, &[])?;
        put(&mut line, "si_detail", row, "name");
        put(&mut line, "against_sales_invoice", row, "parent");
        put(&mut line, "against_sales_order", row, "sales_order");
        put(&mut line, "so_detail", row, "so_detail");
        line.insert("qty".into(), number(qty));
        line.insert("stock_qty".into(), number(qty * num(row, "conversion_factor")));
        line.insert("amount".into(), number(qty * num(row, "rate")));
        line.insert("base_amount".into(), number(qty * num(row, "base_rate")));
        items.push(Value::Object(line));
    }
    doc.insert("items".into(), Value::Array(items));
    for (field, child) in [("taxes", "Sales Taxes and Charges"), ("sales_team", "Sales Team")] {
        let rows = copy_table(ctx, &source, field, child)?;
        doc.insert(field.into(), Value::Array(rows));
    }
    Ok(Value::Object(doc))
}

/// Mapper sederhana header + items (Maintenance Schedule, Stock Entry).
fn plain(
    ctx: &mut Ctx<'_>,
    (doctype, name): (&str, &str),
    (target, child): (&str, &str),
    renames: &[(&str, &str)],
) -> Result<Value> {
    let source = Source::load(ctx, doctype, name)?;
    source.submitted()?;
    let mut doc = map_fields(ctx, target, &source.head, &["naming_series", "status"])?;
    let mut items = Vec::new();
    for row in source.rows("items") {
        let mut line = map_fields(ctx, child, row, &[])?;
        for (to, from) in renames {
            put(&mut line, to, row, from);
        }
        items.push(Value::Object(line));
    }
    doc.insert("items".into(), Value::Array(items));
    Ok(Value::Object(doc))
}

/// `make_purchase_receipt` Purchase Invoice: sisa qty yang belum diterima.
pub fn make_purchase_receipt(ctx: &mut Ctx<'_>, name: &str) -> Result<Value> {
    let source = Source::load(ctx, "Purchase Invoice", name)?;
    source.submitted()?;
    let mut doc = map_fields(
        ctx,
        "Purchase Receipt",
        &source.head,
        &["naming_series", "status"],
    )?;
    let rate = num(&source.head, "conversion_rate");
    let mut items = Vec::new();
    for row in source.rows("items") {
        let pending = num(row, "qty") - num(row, "received_qty");
        if pending <= 0.0 {
            continue;
        }
        let mut line = map_fields(ctx, "Purchase Receipt Item", row, &[])?;
        for (to, from) in [
            ("purchase_invoice_item", "name"),
            ("purchase_invoice", "parent"),
            ("bom", "bom"),
            ("purchase_order", "purchase_order"),
            ("purchase_order_item", "po_detail"),
            ("material_request", "material_request"),
            ("material_request_item", "material_request_item"),
            ("wip_composite_asset", "wip_composite_asset"),
        ] {
            put(&mut line, to, row, from);
        }
        line.insert("qty".into(), number(pending));
        line.insert("received_qty".into(), number(pending));
        line.insert(
            "stock_qty".into(),
            number(pending * num(row, "conversion_factor")),
        );
        line.insert("amount".into(), number(pending * num(row, "rate")));
        line.insert("base_amount".into(), number(pending * num(row, "rate") * rate));
        items.push(Value::Object(line));
    }
    doc.insert("items".into(), Value::Array(items));
    let taxes = copy_table(ctx, &source, "taxes", "Purchase Taxes and Charges")?;
    doc.insert("taxes".into(), Value::Array(taxes));
    Ok(Value::Object(doc))
}

const CROSS_PARTY_FIELD_NO_MAP: [&str; 13] = [
    "tax_category",
    "tax_id",
    "tax_withholding_category",
    "taxes_and_charges",
    "address_display",
    "contact_display",
    "contact_mobile",
    "contact_email",
    "contact_person",
    "shipping_address",
    "dispatch_address",
    "payment_terms_template",
    "language",
];

/// Field rujukan ke dokumen lawan.
fn reference_field(doctype: &str) -> &'static str {
    if doctype.ends_with("Order") {
        "inter_company_order_reference"
    } else {
        "inter_company_invoice_reference"
    }
}

/// Qty (dalam stock UOM) per baris sumber yang sudah dipakai dokumen lawan tersubmit.
fn received(ctx: &mut Ctx<'_>, target: &str, detail: &str, source: &str) -> Result<Vec<(String, f64)>> {
    let filters = [
        (reference_field(target), Value::from(source)),
        ("docstatus", Value::from(1)),
    ];
    let mut out: Vec<(String, f64)> = Vec::new();
    for doc in ctx.store.find(target, &filters)? {
        let filters = [("parent", Value::from(text(&doc, "name")))];
        for item in ctx.store.find(&format!("{target} Item"), &filters)? {
            let key = text(&item, detail).to_string();
            if key.is_empty() {
                continue;
            }
            let qty = num(&item, "stock_qty");
            match out.iter_mut().find(|(k, _)| *k == key) {
                Some((_, total)) => *total += qty,
                None => out.push((key, qty)),
            }
        }
    }
    Ok(out)
}

/// `make_inter_company_transaction`.
pub fn make_inter_company_transaction(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Value> {
    let (target, selling, detail) = match doctype {
        "Sales Invoice" => ("Purchase Invoice", true, Some("sales_invoice_item")),
        "Sales Order" => ("Purchase Order", true, Some("sales_order_item")),
        "Purchase Invoice" => ("Sales Invoice", false, None),
        "Purchase Order" => ("Sales Order", false, Some("purchase_order_item")),
        _ => return throw(format!("Invalid doctype {doctype}")),
    };
    let source = Source::load(ctx, doctype, name)?;
    source.submitted()?;
    require(ctx, target, Perm::Create, "")?;
    // baris yang sudah dipakai: PO ke SO dicatat di Sales Order, sisi jual dicatat di dokumen beli
    let used = match detail {
        Some(detail) => received(ctx, target, detail, name)?,
        None => Vec::new(),
    };
    let own_reference = text(&source.head, reference_field(doctype)).to_string();
    if doctype != "Purchase Invoice"
        && !own_reference.is_empty()
        && !source
            .rows("items")
            .iter()
            .any(|r| used.iter().any(|(k, _)| k == text(r, "name")))
    {
        return throw(format!(
            "Cannot create Intercompany {target}: {doctype} {name} was made from {own_reference}"
        ));
    }

    let company = text(&source.head, "company").to_string();
    let (own_type, own_field, other_type, internal) = if selling {
        ("Customer", "customer", "Supplier", "is_internal_supplier")
    } else {
        ("Supplier", "supplier", "Customer", "is_internal_customer")
    };
    let parties = ctx.store.find(
        other_type,
        &[
            ("represents_company", Value::from(company.as_str())),
            (internal, Value::from(1)),
        ],
    )?;
    let Some(party) = parties.iter().find(|p| num(p, "disabled") == 0.0) else {
        return throw(format!(
            "No {other_type} found for Inter Company Transactions which represents company {company}"
        ));
    };
    let party = text(party, "name").to_string();
    let own = row_of(ctx, own_type, text(&source.head, own_field))?;
    let other_company = text(&own, "represents_company").to_string();
    let price_list = text(
        &source.head,
        if selling {
            "selling_price_list"
        } else {
            "buying_price_list"
        },
    )
    .to_string();
    let prices = row_of(ctx, "Price List", &price_list)?;
    if (num(&prices, "buying") == 0.0 || num(&prices, "selling") == 0.0) && other_company != company {
        return throw("Selected Price List should have buying and selling fields checked.");
    }

    let mut skip: Vec<&str> = CROSS_PARTY_FIELD_NO_MAP.to_vec();
    skip.extend([
        "set_warehouse",
        "cost_center",
        "naming_series",
        "status",
        "company",
    ]);
    skip.extend([
        "customer",
        "customer_name",
        "supplier",
        "supplier_name",
        "debit_to",
        "credit_to",
    ]);
    let mut doc = map_fields(ctx, target, &source.head, &skip)?;
    doc.insert("company".into(), Value::from(other_company.as_str()));
    doc.insert(reference_field(target).into(), Value::from(name));
    if selling {
        doc.insert("supplier".into(), Value::from(party));
        doc.insert("is_internal_supplier".into(), Value::from(1));
        doc.insert("ignore_pricing_rule".into(), Value::from(1));
        doc.insert("buying_price_list".into(), Value::from(price_list));
    } else {
        doc.insert("customer".into(), Value::from(party));
        doc.insert("selling_price_list".into(), Value::from(price_list));
    }
    doc.insert("conversion_rate".into(), Value::from(0));
    doc.insert("plc_conversion_rate".into(), Value::from(0));

    let child = format!("{target} Item");
    let mut items = Vec::new();
    for row in source.rows("items") {
        let taken = used
            .iter()
            .find(|(k, _)| k == text(row, "name"))
            .map_or(0.0, |(_, q)| *q);
        let qty = if taken == 0.0 {
            num(row, "qty")
        } else {
            let factor = num(row, "conversion_factor");
            (num(row, "stock_qty") - taken).max(0.0) / if factor == 0.0 { 1.0 } else { factor }
        };
        if num(row, "closed") != 0.0 || qty <= 0.0 {
            continue;
        }
        let mut line = map_fields(
            ctx,
            &child,
            row,
            &["income_account", "expense_account", "cost_center", "warehouse"],
        )?;
        line.insert("qty".into(), number(qty));
        put(&mut line, "rate", row, "rate");
        match doctype {
            "Sales Invoice" | "Sales Order" => {
                if let Some(detail) = detail {
                    put(&mut line, detail, row, "name");
                }
            }
            "Purchase Order" => {
                put(&mut line, "purchase_order", row, "parent");
                put(&mut line, "purchase_order_item", row, "name");
                put(&mut line, "material_request", row, "material_request");
                put(&mut line, "material_request_item", row, "material_request_item");
            }
            _ => {}
        }
        if target == "Purchase Invoice" && !text(row, "purchase_order_item").is_empty() {
            put(&mut line, "purchase_order", row, "purchase_order");
            put(&mut line, "po_detail", row, "purchase_order_item");
        }
        let template = text(row, "item_tax_template").to_string();
        if !template.is_empty()
            && text(&row_of(ctx, "Item Tax Template", &template)?, "company") != other_company
        {
            line.remove("item_tax_template");
        }
        items.push(Value::Object(line));
    }
    if items.is_empty() {
        return throw(format!(
            "Cannot create Intercompany {target}: all items in the source {doctype} are already covered."
        ));
    }
    doc.insert("items".into(), Value::Array(items));
    Ok(Value::Object(doc))
}

pub fn register(reg: &mut Registry) {
    const SALES: &str = "erpnext.accounts.doctype.sales_invoice.mapper";
    const PURCHASE: &str = "erpnext.accounts.doctype.purchase_invoice.mapper";
    fn source(args: &Row) -> &str {
        args.get("source_name").and_then(Value::as_str).unwrap_or("")
    }
    let mut add = |path: String, method: Method| {
        reg.whitelist(&path, method.methods(&["POST"]));
    };
    add(
        format!("{SALES}.make_delivery_note"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| make_delivery_note(ctx, source(&args))),
    );
    add(
        format!("{SALES}.make_maintenance_schedule"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            plain(
                ctx,
                ("Sales Invoice", source(&args)),
                ("Maintenance Schedule", "Maintenance Schedule Item"),
                &[],
            )
        }),
    );
    add(
        format!("{PURCHASE}.make_purchase_receipt"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| make_purchase_receipt(ctx, source(&args))),
    );
    add(
        format!("{PURCHASE}.make_stock_entry"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            plain(
                ctx,
                ("Purchase Invoice", source(&args)),
                ("Stock Entry", "Stock Entry Detail"),
                &[("transfer_qty", "stock_qty")],
            )
        }),
    );
    add(
        format!("{SALES}.make_inter_company_purchase_invoice"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            make_inter_company_transaction(ctx, "Sales Invoice", source(&args))
        }),
    );
    add(
        format!("{PURCHASE}.make_inter_company_sales_invoice"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            make_inter_company_transaction(ctx, "Purchase Invoice", source(&args))
        }),
    );
    add(
        format!("{SALES}.make_inter_company_transaction"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let doctype = text(&args, "doctype").to_string();
            Ok(json!(make_inter_company_transaction(
                ctx,
                &doctype,
                source(&args)
            )?))
        }),
    );
}
