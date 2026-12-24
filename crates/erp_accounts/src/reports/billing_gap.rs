//! Delivered Items To Be Billed (ACC-07-026), Received Items To Be Billed (ACC-07-044), Billed Items To Be
//! Received (ACC-07-011), dan Inactive Sales Items (ACC-07-033). Port `non_billed_report.py` dan kawan-kawan.
//!
//! Belum: penagihan tingkat order yang dibagi setelah tanggal laporan (`OrderBillingAsOn`).

use std::collections::{BTreeMap, HashMap};

use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::Value;
use frappe_core::report::ReportResult;
use frappe_core::store::Row;
use frappe_core::{Ctx, Result};

use super::ledger::{column, company_permitted, row, visible};
use super::{date, get, num, number, on, throw, with_children};

/// Semua baris DocType (kosong bila tidak terdaftar).
fn all(ctx: &mut Ctx<'_>, doctype: &str) -> Result<Vec<Row>> {
    if !ctx.registry.has(doctype) {
        return Ok(Vec::new());
    }
    ctx.store.find(doctype, &[])
}

/// Induk tersubmit per nama.
fn submitted(ctx: &mut Ctx<'_>, doctype: &str) -> Result<HashMap<String, Row>> {
    Ok(all(ctx, doctype)?
        .into_iter()
        .filter(|r| num(r, "docstatus") as i64 == 1)
        .map(|r| (get(&r, "name").to_string(), r))
        .collect())
}

/// Item stok atau aset tetap.
fn goods(ctx: &mut Ctx<'_>) -> Result<Vec<String>> {
    Ok(all(ctx, "Item")?
        .iter()
        .filter(|r| on(r, "is_stock_item") || on(r, "is_fixed_asset"))
        .map(|r| get(r, "name").to_string())
        .collect())
}

fn add(map: &mut HashMap<String, f64>, key: &str, value: f64) {
    if !key.is_empty() {
        *map.entry(key.to_string()).or_default() += value;
    }
}

struct Links {
    doctype: &'static str,
    child: &'static str,
    invoice: &'static str,
    invoice_child: &'static str,
    invoice_link: &'static str,
    billing_flag: &'static str,
    return_link: &'static str,
    party: &'static str,
    party_type: &'static str,
    sales: bool,
}

const DELIVERED: Links = Links {
    doctype: "Delivery Note",
    child: "Delivery Note Item",
    invoice: "Sales Invoice",
    invoice_child: "Sales Invoice Item",
    invoice_link: "dn_detail",
    billing_flag: "update_billed_amount_in_delivery_note",
    return_link: "dn_detail",
    party: "customer",
    party_type: "Customer",
    sales: true,
};

const RECEIVED: Links = Links {
    doctype: "Purchase Receipt",
    child: "Purchase Receipt Item",
    invoice: "Purchase Invoice",
    invoice_child: "Purchase Invoice Item",
    invoice_link: "pr_detail",
    billing_flag: "update_billed_amount_in_purchase_receipt",
    return_link: "purchase_receipt_item",
    party: "supplier",
    party_type: "Supplier",
    sales: false,
};

pub fn delivered_to_bill(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    to_bill(ctx, filters, &DELIVERED)
}

pub fn received_to_bill(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    to_bill(ctx, filters, &RECEIVED)
}

fn to_bill(ctx: &mut Ctx<'_>, filters: &Row, links: &Links) -> Result<ReportResult> {
    let company = get(filters, "company");
    company_permitted(ctx, company)?;
    let as_on = date(filters, "posting_date");
    let columns = vec![
        column("name", links.doctype, "Link", links.doctype, 160),
        column("date", "Date", "Date", "", 100),
        column(links.party, links.party_type, "Link", links.party_type, 120),
        column(
            &format!("{}_name", links.party),
            &format!("{} Name", links.party_type),
            "Data",
            "",
            120,
        ),
        column("item_code", "Item Code", "Link", "Item", 120),
        column(
            "amount",
            "Amount",
            "Currency",
            "Company:company:default_currency",
            100,
        ),
        column(
            "billed_amount",
            "Billed Amount",
            "Currency",
            "Company:company:default_currency",
            100,
        ),
        column(
            "returned_amount",
            "Returned Amount",
            "Currency",
            "Company:company:default_currency",
            120,
        ),
        column(
            "pending_amount",
            "Pending Amount",
            "Currency",
            "Company:company:default_currency",
            120,
        ),
        column("item_name", "Item Name", "Data", "", 120),
        column("description", "Description", "Data", "", 120),
        column("project", "Project", "Link", "Project", 120),
    ];

    // yang ditagih per baris: setelah tanggal (nilai) dan sampai tanggal (qty)
    let invoices = submitted(ctx, links.invoice)?;
    let mut later: HashMap<String, f64> = HashMap::new();
    let mut billed_qty: HashMap<String, f64> = HashMap::new();
    for item in all(ctx, links.invoice_child)? {
        let Some(invoice) = invoices.get(get(&item, "parent")) else {
            continue;
        };
        if on(invoice, "is_return") && !on(invoice, links.billing_flag) {
            continue;
        }
        let detail = get(&item, links.invoice_link);
        if date(invoice, "posting_date") > as_on {
            add(&mut later, detail, num(&item, "amount"));
        } else {
            add(&mut billed_qty, detail, num(&item, "qty"));
        }
    }

    let documents = submitted(ctx, links.doctype)?;
    let items = all(ctx, links.child)?;
    let mut returned: HashMap<String, f64> = HashMap::new();
    for item in &items {
        let Some(doc) = documents.get(get(item, "parent")) else {
            continue;
        };
        if !on(doc, "is_return") || date(doc, "posting_date") > as_on {
            continue;
        }
        if !links.sales && on(item, "return_qty_from_rejected_warehouse") {
            continue;
        }
        add(
            &mut returned,
            get(item, links.return_link),
            -num(item, "stock_qty"),
        );
    }

    let goods = goods(ctx)?;
    let wanted = get(
        filters,
        if links.sales {
            "delivery_note"
        } else {
            "purchase_receipt"
        },
    );
    let allowed: Vec<String> = visible(ctx, links.doctype, documents.values().cloned().collect())?
        .iter()
        .map(|r| get(r, "name").to_string())
        .collect();
    let mut rows: Vec<(String, i64, Row)> = Vec::new();
    for item in &items {
        let Some(doc) = documents.get(get(item, "parent")) else {
            continue;
        };
        let name = get(doc, "name").to_string();
        let detail = get(item, "name");
        let after = later.get(detail).copied().unwrap_or(0.0);
        if get(doc, "status") == "Closed"
            || on(item, "closed")
            || (get(doc, "status") == "Completed" && after == 0.0)
            || get(doc, "company") != company
            || date(doc, "posting_date") > as_on
            || num(item, "amount") <= 0.0
            || !goods.iter().any(|g| g == get(item, "item_code"))
            || !allowed.contains(&name)
            || (!wanted.is_empty() && name != wanted)
        {
            continue;
        }
        let rate = match num(doc, "conversion_rate") {
            r if r != 0.0 => r,
            _ => 1.0,
        };
        let billed = (num(item, "billed_amt") - after) * rate;
        let factor = match num(item, "conversion_factor") {
            f if f != 0.0 => f,
            _ => 1.0,
        };
        let back = returned.get(detail).copied().unwrap_or(0.0);
        let returned_amount = num(item, "base_rate") * back / factor;
        let amount = num(item, "base_amount");
        if amount - (billed * 100.0).round() / 100.0 - returned_amount <= 0.0 {
            continue;
        }
        if links.sales && billed_qty.get(detail).copied().unwrap_or(0.0) >= num(item, "qty") - back / factor {
            continue;
        }
        let project = if links.sales {
            get(doc, "project")
        } else {
            get(item, "project")
        };
        let mut out = row([
            ("name", Value::from(name.as_str())),
            ("date", Value::from(get(doc, "posting_date"))),
            ("item_code", Value::from(get(item, "item_code"))),
            ("amount", number(amount)),
            ("billed_amount", number(billed)),
            ("returned_amount", number(returned_amount)),
            ("pending_amount", number(amount - billed - returned_amount)),
            ("item_name", Value::from(get(item, "item_name"))),
            ("description", Value::from(get(item, "description"))),
            ("project", Value::from(project)),
            ("company", Value::from(company)),
        ]);
        for key in [links.party.to_string(), format!("{}_name", links.party)] {
            let value = Value::from(get(doc, &key));
            out.insert(key, value);
        }
        rows.push((name, num(item, "idx") as i64, out));
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    Ok(ReportResult {
        columns,
        result: rows.into_iter().map(|r| r.2).collect(),
        ..ReportResult::default()
    })
}

/// Qty retur per baris invoice (`get_returned_as_on`): semua, yang ikut stok, dan yang hanya tagihan.
/// Klaim satu baris invoice atas satu baris penerimaan; urutan field = urutan pembagian.
struct Claim {
    posting: Option<NaiveDate>,
    invoice: String,
    idx: i64,
    item: String,
    billed: f64,
}

#[derive(Default, Clone, Copy)]
struct Returned {
    qty: f64,
    stock: f64,
    billing_only: f64,
}

pub fn billed_to_receive(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let company = get(filters, "company");
    company_permitted(ctx, company)?;
    let as_on = date(filters, "posting_date");
    let columns = vec![
        column("name", "Purchase Invoice", "Link", "Purchase Invoice", 170),
        column("supplier", "Supplier", "Link", "Supplier", 120),
        column("posting_date", "Posting Date", "Date", "", 100),
        column("item_code", "Item Code", "Link", "Item", 100),
        column("item_name", "Item Name", "Data", "", 100),
        column("uom", "UOM", "Link", "UOM", 100),
        column("qty", "Invoiced Qty", "Float", "", 100),
        column("received_qty", "Received Qty", "Float", "", 100),
        column("returned_qty", "Returned Qty", "Float", "", 100),
        column("rate", "Rate", "Currency", "", 100),
        column("amount", "Amount", "Currency", "", 100),
    ];
    let before = |doc: &Row| date(doc, "posting_date") <= as_on;
    let invoices = submitted(ctx, "Purchase Invoice")?;
    let invoice_items = all(ctx, "Purchase Invoice Item")?;
    let receipts = submitted(ctx, "Purchase Receipt")?;
    let receipt_items = all(ctx, "Purchase Receipt Item")?;
    let by_name = |rows: &[Row]| -> HashMap<String, Row> {
        rows.iter()
            .map(|r| (get(r, "name").to_string(), r.clone()))
            .collect()
    };
    let invoice_rows = by_name(&invoice_items);
    let receipt_rows = by_name(&receipt_items);

    // diterima langsung dari invoice, dan retur penerimaan (per baris invoice dan per baris penerimaan)
    let mut received: HashMap<String, f64> = HashMap::new();
    let mut invoice_first: HashMap<String, f64> = HashMap::new();
    let mut receipt_back: HashMap<String, f64> = HashMap::new();
    for item in &receipt_items {
        let Some(receipt) = receipts.get(get(item, "parent")).filter(|r| before(r)) else {
            continue;
        };
        add(
            &mut received,
            get(item, "purchase_invoice_item"),
            num(item, "received_qty"),
        );
        if !on(receipt, "is_return") {
            continue;
        }
        if let Some(original) = receipt_rows.get(get(item, "purchase_receipt_item")) {
            let qty = -num(item, "received_qty");
            add(&mut invoice_first, get(original, "purchase_invoice_item"), qty);
            add(&mut receipt_back, get(original, "name"), qty);
        }
    }

    let mut returns: HashMap<String, Returned> = HashMap::new();
    for item in &invoice_items {
        let Some(note) = invoices.get(get(item, "parent")) else {
            continue;
        };
        if !on(note, "is_return") || !before(note) {
            continue;
        }
        let Some(original) = invoice_rows.get(get(item, "purchase_invoice_item")) else {
            continue;
        };
        let factor = match num(original, "conversion_factor") {
            f if f != 0.0 => f,
            _ => 1.0,
        };
        let qty = -num(item, "qty") * num(item, "conversion_factor") / factor;
        let entry = returns.entry(get(original, "name").to_string()).or_default();
        entry.qty += qty;
        if on(note, "update_stock") {
            entry.stock += -num(item, "received_qty") * num(item, "conversion_factor") / factor;
        } else {
            entry.billing_only += qty;
        }
    }

    // penerimaan lebih dulu: qty satu baris penerimaan dibagikan ke invoice sesuai urutan posting
    let mut claims: BTreeMap<String, Vec<Claim>> = BTreeMap::new();
    for item in &invoice_items {
        let Some(invoice) = invoices.get(get(item, "parent")) else {
            continue;
        };
        if on(invoice, "is_return") || !before(invoice) {
            continue;
        }
        let Some(receipt_row) = receipt_rows.get(get(item, "pr_detail")) else {
            continue;
        };
        if !receipts.get(get(receipt_row, "parent")).is_some_and(before) {
            continue;
        }
        let name = get(item, "name").to_string();
        let billed = num(item, "qty") - returns.get(&name).map_or(0.0, |r| r.billing_only);
        claims
            .entry(get(receipt_row, "name").to_string())
            .or_default()
            .push(Claim {
                posting: date(invoice, "posting_date"),
                invoice: get(invoice, "name").to_string(),
                idx: num(item, "idx") as i64,
                item: name,
                billed,
            });
    }
    let mut receipt_first: HashMap<String, f64> = HashMap::new();
    for (receipt_row, mut list) in claims {
        list.sort_by(|a, b| (a.posting, &a.invoice, a.idx).cmp(&(b.posting, &b.invoice, b.idx)));
        let total = receipt_rows
            .get(&receipt_row)
            .map_or(0.0, |r| num(r, "received_qty"))
            - receipt_back.get(&receipt_row).copied().unwrap_or(0.0);
        let mut used = 0.0;
        for claim in list {
            let free = total - used;
            used += claim.billed;
            receipt_first.insert(claim.item, claim.billed.min(free.max(0.0)));
        }
    }

    let goods = goods(ctx)?;
    let wanted = get(filters, "purchase_invoice");
    let allowed: Vec<String> = visible(ctx, "Purchase Invoice", invoices.values().cloned().collect())?
        .iter()
        .map(|r| get(r, "name").to_string())
        .collect();
    let value_of = |map: &HashMap<String, f64>, key: &str| map.get(key).copied().unwrap_or(0.0);
    let mut rows = Vec::new();
    for item in &invoice_items {
        let Some(invoice) = invoices.get(get(item, "parent")) else {
            continue;
        };
        let name = get(invoice, "name").to_string();
        if get(invoice, "company") != company
            || !before(invoice)
            || on(invoice, "update_stock")
            || get(invoice, "is_opening") == "Yes"
            || on(invoice, "is_return")
            || !goods.iter().any(|g| g == get(item, "item_code"))
            || !allowed.contains(&name)
            || (!wanted.is_empty() && name != wanted)
        {
            continue;
        }
        let detail = get(item, "name");
        let back = returns.get(detail).copied().unwrap_or_default();
        let got = value_of(&received, detail) - value_of(&invoice_first, detail)
            + value_of(&receipt_first, detail)
            - back.stock;
        if num(item, "qty") <= got + back.qty {
            continue;
        }
        let out = row([
            ("name", Value::from(name.as_str())),
            ("supplier", Value::from(get(invoice, "supplier"))),
            ("company", Value::from(company)),
            ("posting_date", Value::from(get(invoice, "posting_date"))),
            ("currency", Value::from(get(invoice, "currency"))),
            ("item_code", Value::from(get(item, "item_code"))),
            ("item_name", Value::from(get(item, "item_name"))),
            ("uom", Value::from(get(item, "uom"))),
            ("qty", number(num(item, "qty"))),
            ("received_qty", number(got)),
            ("returned_qty", number(back.qty)),
            ("rate", number(num(item, "rate"))),
            ("amount", number(num(item, "amount"))),
        ]);
        rows.push((date(invoice, "posting_date"), num(item, "idx") as i64, name, out));
    }
    rows.sort_by(|a, b| (a.0, a.1, &a.2).cmp(&(b.0, b.1, &b.2)));
    Ok(ReportResult {
        columns,
        result: rows.into_iter().map(|r| r.3).collect(),
        ..ReportResult::default()
    })
}

pub fn inactive_sales_items(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let columns = vec![
        column("territory", "Territory", "Link", "Territory", 100),
        column("item_group", "Item Group", "Link", "Item Group", 150),
        column("item", "Item", "Link", "Item", 150),
        column("item_name", "Item Name", "Data", "", 150),
        column("customer", "Customer", "Link", "Customer", 100),
        column("last_order_date", "Last Order Date", "Date", "", 100),
        column("qty", "Quantity", "Float", "", 100),
        column("days_since_last_order", "Days Since Last Order", "Int", "", 100),
    ];
    let based_on = get(filters, "based_on");
    let (child, date_field) = match based_on {
        "Sales Order" => ("Sales Order Item", "transaction_date"),
        "Sales Invoice" => ("Sales Invoice Item", "posting_date"),
        other => return throw(format!("Invalid value {other} for 'Based On'")),
    };
    let days = num(filters, "days") as i64;
    let today = ctx.now().date();
    let parents = submitted(ctx, based_on)?;
    // penjualan terakhir per (item, territory): (umur, customer, tanggal, qty)
    let mut last: HashMap<(String, String), (i64, String, String, f64)> = HashMap::new();
    for item in all(ctx, child)? {
        let Some(parent) = parents.get(get(&item, "parent")) else {
            continue;
        };
        let Some(sold) = date(parent, date_field) else {
            continue;
        };
        if based_on == "Sales Invoice" && on(parent, "is_return") {
            continue;
        }
        let key = (
            get(&item, "item_code").to_string(),
            get(parent, "territory").to_string(),
        );
        let found = (
            (today - sold).num_days(),
            get(parent, "customer").to_string(),
            get(parent, date_field).to_string(),
            num(&item, "qty"),
        );
        if last.get(&key).is_none_or(|old| found.0 < old.0) {
            last.insert(key, found);
        }
    }
    let groups = match get(filters, "item_group") {
        "" => Vec::new(),
        group => with_children(ctx, "Item Group", &[group.to_string()])?,
    };
    let mut items: Vec<Row> = all(ctx, "Item")?
        .into_iter()
        .filter(|r| {
            !on(r, "disabled")
                && on(r, "is_stock_item")
                && !on(r, "has_variants")
                && (groups.is_empty() || groups.iter().any(|g| g == get(r, "item_group")))
                && (get(filters, "item").is_empty() || get(r, "name") == get(filters, "item"))
        })
        .collect();
    items.sort_by(|a, b| get(a, "name").cmp(get(b, "name")));
    let mut territories: Vec<String> = all(ctx, "Territory")?
        .iter()
        .map(|r| get(r, "name").to_string())
        .filter(|n| get(filters, "territory").is_empty() || n == get(filters, "territory"))
        .collect();
    territories.sort();
    let mut result = Vec::new();
    for territory in territories {
        let subtree = with_children(ctx, "Territory", std::slice::from_ref(&territory))?;
        for item in &items {
            let code = get(item, "item_code");
            let sale = subtree
                .iter()
                .filter_map(|t| last.get(&(code.to_string(), t.clone())))
                .min_by_key(|s| s.0);
            let mut out = row([
                ("territory", Value::from(territory.as_str())),
                ("item_group", Value::from(get(item, "item_group"))),
                ("item", Value::from(code)),
                ("item_name", Value::from(get(item, "item_name"))),
            ]);
            if let Some((age, customer, sold, qty)) = sale {
                if *age <= days {
                    continue;
                }
                out.insert("customer".into(), Value::from(customer.as_str()));
                out.insert("last_order_date".into(), Value::from(sold.as_str()));
                out.insert("qty".into(), number(*qty));
                out.insert("days_since_last_order".into(), Value::from(*age));
            }
            result.push(out);
        }
    }
    Ok(ReportResult {
        columns,
        result,
        ..ReportResult::default()
    })
}
