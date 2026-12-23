//! Item-wise Sales Register (ACC-07-036) dan Item-wise Purchase Register (ACC-07-035). Rincian pajak per item
//! tidak disimpan, jadi dihitung ulang dari faktur.
//!
//! Belum: kolom tambahan dari laporan turunan dan akhiran hash untuk akun pajak yang nama kuncinya bentrok.

use std::collections::{BTreeMap, HashMap};

use frappe_core::document;
use frappe_core::meta::serde_json::Value;
use frappe_core::report::{Column, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result};

use super::ledger::{column, row, visible};
use super::{
    company_currency, date, get, name_map, num, number, on, throw, validate_date_range, with_children,
};
use crate::{PurchaseInvoice, SalesInvoice};

struct Line {
    invoice: Row,
    item: Row,
    cells: Row,
    total: f64,
}

#[derive(Default)]
struct Totals {
    qty: f64,
    amount: f64,
    tax: f64,
    other: f64,
    total: f64,
    percent: f64,
    taxes: BTreeMap<String, f64>,
}

impl Totals {
    fn add(&mut self, other: &Totals) {
        self.qty += other.qty;
        self.amount += other.amount;
        self.tax += other.tax;
        self.other += other.other;
        self.total += other.total;
        self.percent += other.percent;
        for (key, value) in &other.taxes {
            *self.taxes.entry(key.clone()).or_default() += value;
        }
    }

    fn of(cells: &Row, keys: &[String]) -> Totals {
        Totals {
            qty: num(cells, "stock_qty"),
            amount: num(cells, "amount"),
            tax: num(cells, "total_tax"),
            other: num(cells, "total_other_charges"),
            total: num(cells, "total"),
            percent: num(cells, "percent_gt"),
            taxes: keys
                .iter()
                .map(|k| (k.clone(), num(cells, &format!("{k}_amount"))))
                .collect(),
        }
    }

    fn row(&self, label_field: &str, label: &str) -> Row {
        let mut out = row([
            (label_field, Value::from(label)),
            ("stock_qty", number(self.qty)),
            ("amount", number(self.amount)),
            ("bold", Value::from(1)),
            ("total_tax", number(self.tax)),
            ("total_other_charges", number(self.other)),
            ("total", number(self.total)),
            ("percent_gt", number(self.percent)),
        ]);
        for (key, value) in &self.taxes {
            out.insert(format!("{key}_amount"), number(*value));
        }
        out
    }
}

fn scrub(account: &str) -> String {
    account.replace([' ', '-'], "_").to_lowercase()
}

fn columns(filters: &Row, sales: bool) -> Vec<Column> {
    let group = get(filters, "group_by");
    let link = |f: &str, label: &str, options: &str, width: u32| column(f, label, "Link", options, width);
    let invoice = if sales {
        "Sales Invoice"
    } else {
        "Purchase Invoice"
    };
    let mut out = Vec::new();
    if group != "Item" {
        out.push(link("item_code", "Item Code", "Item", 120));
        out.push(column("item_name", "Item Name", "Data", "", 120));
    }
    if group != "Item" && group != "Item Group" {
        out.push(link("item_group", "Item Group", "Item Group", 120));
    }
    out.push(column("description", "Description", "Data", "", 150));
    out.push(link("invoice", "Invoice", invoice, 150));
    out.push(column("posting_date", "Posting Date", "Date", "", 120));
    if sales {
        if group != "Customer" {
            out.push(link("customer_group", "Customer Group", "Customer Group", 120));
        }
        if group != "Customer" && group != "Customer Group" {
            out.push(link("customer", "Customer", "Customer", 120));
            out.push(column("customer_name", "Customer Name", "Data", "", 120));
        }
        out.push(link("debit_to", "Receivable Account", "Account", 80));
        out.push(column("mode_of_payment", "Mode Of Payment", "Data", "", 120));
        if group != "Territory" {
            out.push(link("territory", "Territory", "Territory", 80));
        }
    } else {
        if group != "Supplier" {
            out.push(link("supplier", "Supplier", "Supplier", 120));
            out.push(column("supplier_name", "Supplier Name", "Data", "", 120));
        }
        out.push(link("credit_to", "Payable Account", "Account", 80));
        out.push(link("mode_of_payment", "Mode Of Payment", "Mode of Payment", 120));
    }
    out.push(link("project", "Project", "Project", 80));
    out.push(link("company", "Company", "Company", 80));
    if sales {
        out.push(link("sales_order", "Sales Order", "Sales Order", 100));
        out.push(column(
            "delivery_note",
            "Delivery Note",
            "Dynamic Link",
            "delivery_doctype",
            100,
        ));
        out.push(link("income_account", "Income Account", "Account", 100));
        out.push(link("cost_center", "Cost Center", "Cost Center", 100));
    } else {
        out.push(link("purchase_order", "Purchase Order", "Purchase Order", 100));
        out.push(link(
            "purchase_receipt",
            "Purchase Receipt",
            "Purchase Receipt",
            100,
        ));
        out.push(link("expense_account", "Expense Account", "Account", 100));
    }
    out.push(column("stock_qty", "Stock Qty", "Float", "", 100));
    out.push(link("stock_uom", "Stock UOM", "UOM", 100));
    out.push(column("rate", "Rate", "Float", "currency", 100));
    out.push(column("amount", "Amount", "Currency", "currency", 100));
    if !group.is_empty() {
        out.push(column("percent_gt", "% Of Grand Total", "Float", "", 80));
    }
    out
}

/// Baris anak per induk, urut `idx`.
fn children(ctx: &mut Ctx<'_>, doctype: &str, parenttype: &str) -> Result<HashMap<String, Vec<Row>>> {
    let mut out: HashMap<String, Vec<Row>> = HashMap::new();
    if !ctx.registry.has(doctype) {
        return Ok(out);
    }
    for r in ctx
        .store
        .find(doctype, &[("parenttype", Value::from(parenttype))])?
    {
        out.entry(get(&r, "parent").to_string()).or_default().push(r);
    }
    for rows in out.values_mut() {
        rows.sort_by_key(|r| num(r, "idx") as i64);
    }
    Ok(out)
}

fn invoice_matches(filters: &Row, r: &Row, sales: bool) -> bool {
    let same = |key: &str, field: &str| get(filters, key).is_empty() || get(r, field) == get(filters, key);
    let posting = date(r, "posting_date");
    same("company", "company")
        && date(filters, "from_date").is_none_or(|f| posting.is_some_and(|d| d >= f))
        && date(filters, "to_date").is_none_or(|t| posting.is_some_and(|d| d <= t))
        && if sales {
            same("customer", "customer") && same("customer_group", "customer_group")
        } else {
            same("supplier", "supplier") && same("mode_of_payment", "mode_of_payment")
        }
}

pub fn sales_register(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    execute(ctx, filters, true)
}

pub fn purchase_register(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    execute(ctx, filters, false)
}

fn execute(ctx: &mut Ctx<'_>, filters: &Row, sales: bool) -> Result<ReportResult> {
    validate_date_range(filters)?;
    if get(filters, "company").is_empty() {
        return throw("Company is mandatory");
    }
    let (invoice_type, item_type, tax_type) = if sales {
        ("Sales Invoice", "Sales Invoice Item", "Sales Taxes and Charges")
    } else {
        (
            "Purchase Invoice",
            "Purchase Invoice Item",
            "Purchase Taxes and Charges",
        )
    };
    let currency = company_currency(ctx, get(filters, "company"))?;
    let found = ctx.store.find(invoice_type, &[("docstatus", Value::from(1))])?;
    let found: Vec<Row> = visible(ctx, invoice_type, found)?
        .into_iter()
        .filter(|r| invoice_matches(filters, r, sales))
        .collect();
    let items = children(ctx, item_type, invoice_type)?;
    let taxes = children(ctx, tax_type, invoice_type)?;
    let payments = if sales {
        children(ctx, "Sales Invoice Payment", invoice_type)?
    } else {
        HashMap::new()
    };

    let groups = match get(filters, "item_group") {
        "" => Vec::new(),
        group => with_children(ctx, "Item Group", &[group.to_string()])?,
    };
    let warehouses = match get(filters, "warehouse") {
        w if !w.is_empty() && sales => with_children(ctx, "Warehouse", &[w.to_string()])?,
        _ => Vec::new(),
    };
    let account_types = name_map(ctx, "Account", "account_type")?;
    let item_names = name_map(ctx, "Item", "item_name")?;
    let item_groups = name_map(ctx, "Item", "item_group")?;

    // surat jalan atau penerimaan per baris order
    let (delivery_type, delivery_link, order_item) = if sales {
        ("Delivery Note Item", "so_detail", "so_detail")
    } else {
        ("Purchase Receipt Item", "purchase_order_item", "po_detail")
    };
    let mut deliveries: HashMap<String, Vec<String>> = HashMap::new();
    if ctx.registry.has(delivery_type) {
        for r in ctx.store.find(delivery_type, &[("docstatus", Value::from(1))])? {
            let entry = deliveries.entry(get(&r, delivery_link).to_string()).or_default();
            let parent = get(&r, "parent").to_string();
            if !entry.contains(&parent) {
                entry.push(parent);
            }
        }
    }

    let mut lines = Vec::new();
    let mut tax_accounts: BTreeMap<String, String> = BTreeMap::new();
    for invoice in found {
        let name = get(&invoice, "name").to_string();
        let rows = items.get(&name).cloned().unwrap_or_default();
        let mop: Vec<&str> = payments
            .get(&name)
            .into_iter()
            .flatten()
            .map(|p| get(p, "mode_of_payment"))
            .filter(|m| !m.is_empty())
            .collect();
        let wanted_mode = get(filters, "mode_of_payment");
        if sales && !wanted_mode.is_empty() && !mop.contains(&wanted_mode) {
            continue;
        }
        let tax_rows = taxes.get(&name).cloned().unwrap_or_default();
        let breakup = if tax_rows.is_empty() {
            Vec::new()
        } else if sales {
            let doc: SalesInvoice = document::get(ctx, &name)?;
            doc.item_wise_taxes(ctx)?
        } else {
            let doc: PurchaseInvoice = document::get(ctx, &name)?;
            doc.item_wise_taxes(ctx)?
        };
        for (position, item) in rows.iter().enumerate() {
            let account_field = if sales {
                "income_account"
            } else {
                "expense_account"
            };
            let wanted = |key: &str, field: &str| {
                get(filters, key).is_empty() || get(item, field) == get(filters, key)
            };
            if !wanted("item_code", "item_code")
                || !wanted("brand", "brand")
                || !(groups.is_empty() || groups.iter().any(|g| g == get(item, "item_group")))
                || !(warehouses.is_empty() || warehouses.iter().any(|w| w == get(item, "warehouse")))
                || (sales
                    && !(wanted("income_account", account_field)
                        || get(item, "deferred_revenue_account") == get(filters, "income_account")
                        || get(&invoice, "unrealized_profit_loss_account") == get(filters, "income_account")))
            {
                continue;
            }
            let code = get(item, "item_code");
            let item_name = match get(item, "item_name") {
                "" => item_names.get(code).map_or("", String::as_str),
                n => n,
            };
            let item_group = match get(item, "item_group") {
                "" => item_groups.get(code).map_or("", String::as_str),
                g => g,
            };
            let net = num(item, "base_net_amount");
            let stock_qty = num(item, "stock_qty");
            let so_names = deliveries
                .get(get(item, order_item))
                .map(|v| v.join(", "))
                .unwrap_or_default();
            let mut cells = row([
                ("item_code", Value::from(code)),
                ("item_name", Value::from(item_name)),
                ("item_group", Value::from(item_group)),
                ("description", Value::from(get(item, "description"))),
                ("invoice", Value::from(name.as_str())),
                ("posting_date", Value::from(get(&invoice, "posting_date"))),
                ("project", Value::from(get(item, "project"))),
                ("company", Value::from(get(&invoice, "company"))),
                ("stock_qty", number(stock_qty)),
                ("stock_uom", Value::from(get(item, "stock_uom"))),
                ("amount", number(net)),
                ("currency", Value::from(currency.as_str())),
            ]);
            let mut set = |key: &str, value: Value| {
                cells.insert(key.to_string(), value);
            };
            if sales {
                let customer_group = match get(&invoice, "customer_group") {
                    "" => "Not Specified",
                    g => g,
                };
                let territory = match get(&invoice, "territory") {
                    "" => "Not Specified",
                    t => t,
                };
                for key in ["customer", "customer_name", "debit_to"] {
                    set(key, Value::from(get(&invoice, key)));
                }
                set("customer_group", Value::from(customer_group));
                set("territory", Value::from(territory));
                set("mode_of_payment", Value::from(mop.join(", ")));
                set("sales_order", Value::from(get(item, "sales_order")));
                let (kind, note) = if !get(item, "delivery_note").is_empty() {
                    ("Delivery Note", get(item, "delivery_note").to_string())
                } else if on(&invoice, "update_stock") {
                    ("Sales Invoice", name.clone())
                } else {
                    ("Delivery Note", so_names)
                };
                set("delivery_doctype", Value::from(kind));
                set("delivery_note", Value::from(note));
                let income = if on(item, "enable_deferred_revenue") {
                    get(item, "deferred_revenue_account")
                } else if on(&invoice, "is_internal_customer") {
                    get(&invoice, "unrealized_profit_loss_account")
                } else {
                    get(item, "income_account")
                };
                set("income_account", Value::from(income));
                set("cost_center", Value::from(get(item, "cost_center")));
                let rate = if get(item, "stock_uom") != get(item, "uom") && stock_qty != 0.0 {
                    num(item, "base_net_rate") * num(item, "qty") / stock_qty
                } else {
                    num(item, "base_net_rate")
                };
                set("rate", number(rate));
            } else {
                for key in ["supplier", "supplier_name", "credit_to", "mode_of_payment"] {
                    set(key, Value::from(get(&invoice, key)));
                }
                set("purchase_order", Value::from(get(item, "purchase_order")));
                let receipt = match get(item, "purchase_receipt") {
                    "" => so_names,
                    r => r.to_string(),
                };
                set("purchase_receipt", Value::from(receipt));
                let expense = [
                    get(&invoice, "unrealized_profit_loss_account"),
                    get(item, "expense_account"),
                ]
                .into_iter()
                .find(|a| !a.is_empty())
                .unwrap_or_default();
                set("expense_account", Value::from(expense));
                set(
                    "rate",
                    number(if stock_qty != 0.0 { net / stock_qty } else { net }),
                );
            }

            // pajak baris ini per akun
            let mut per_account: BTreeMap<String, (Option<f64>, f64, bool)> = BTreeMap::new();
            for detail in breakup.iter().filter(|d| d.item == position) {
                let Some(tax) = tax_rows.get(detail.tax) else {
                    continue;
                };
                if !sales
                    && !(matches!(get(tax, "category"), "Total" | "Valuation and Total")
                        && num(tax, "base_tax_amount_after_discount_amount") != 0.0)
                {
                    continue;
                }
                let account = match get(tax, "account_head") {
                    "" => get(tax, "description"),
                    a => a,
                };
                let key = scrub(account);
                if detail.amount != 0.0 {
                    tax_accounts
                        .entry(key.clone())
                        .or_insert_with(|| account.to_string());
                }
                let rate = (detail.rate != 0.0).then_some(detail.rate);
                let other = account_types.get(account).is_none_or(|t| t != "Tax");
                let entry = per_account.entry(key).or_insert((Some(0.0), 0.0, other));
                entry.0 = entry.0.zip(rate).map(|(a, b)| a + b);
                entry.1 += detail.amount;
            }
            lines.push(Line {
                invoice: invoice.clone(),
                item: item.clone(),
                total: 0.0,
                cells: {
                    let (mut tax_total, mut other_total) = (0.0, 0.0);
                    for (key, (rate, amount, other)) in per_account {
                        cells.insert(
                            format!("{key}_rate"),
                            rate.map_or_else(|| Value::from("NA"), number),
                        );
                        cells.insert(format!("{key}_amount"), number(amount));
                        if other {
                            other_total += amount;
                        } else {
                            tax_total += amount;
                        }
                    }
                    cells.insert("total_tax".into(), number(tax_total));
                    cells.insert("total_other_charges".into(), number(other_total));
                    cells.insert("total".into(), number(net + tax_total + other_total));
                    cells
                },
            });
        }
    }

    let keys: Vec<String> = tax_accounts.keys().cloned().collect();
    for line in &mut lines {
        for key in &keys {
            for suffix in ["rate", "amount"] {
                line.cells
                    .entry(format!("{key}_{suffix}"))
                    .or_insert_with(|| Value::from(0));
            }
        }
        line.total = num(&line.cells, "total");
    }
    let mut columns = columns(filters, sales);
    for (key, account) in &tax_accounts {
        columns.push(column(
            &format!("{key}_rate"),
            &format!("{account} Rate"),
            "Float",
            "",
            100,
        ));
        columns.push(column(
            &format!("{key}_amount"),
            &format!("{account} Amount"),
            "Currency",
            "currency",
            100,
        ));
    }
    for (field, label) in [
        ("total_tax", "Total Tax"),
        ("total_other_charges", "Total Other Charges"),
        ("total", "Total"),
    ] {
        columns.push(column(field, label, "Currency", "currency", 100));
    }
    columns.push(column("currency", "Currency", "Currency", "", 80));
    if lines.is_empty() {
        return Ok(ReportResult {
            columns,
            ..ReportResult::default()
        });
    }

    let group = get(filters, "group_by").to_string();
    let group_value = |line: &Line| -> String {
        match group.as_str() {
            "Item" => get(&line.cells, "item_code").to_string(),
            "Invoice" => get(&line.cells, "invoice").to_string(),
            "Customer" => get(&line.cells, "customer").to_string(),
            "Customer Group" => get(&line.cells, "customer_group").to_string(),
            "Territory" => get(&line.cells, "territory").to_string(),
            "Supplier" => get(&line.cells, "supplier").to_string(),
            "Item Group" => get(&line.cells, "item_group").to_string(),
            _ => String::new(),
        }
    };
    lines.sort_by(|a, b| {
        let order = match group.as_str() {
            "" => date(&b.invoice, "posting_date")
                .cmp(&date(&a.invoice, "posting_date"))
                .then_with(|| get(&b.item, "item_group").cmp(get(&a.item, "item_group"))),
            "Item" | "Item Group" => group_value(a).cmp(&group_value(b)),
            _ => group_value(b).cmp(&group_value(a)),
        };
        order
            .then_with(|| get(&a.invoice, "name").cmp(get(&b.invoice, "name")))
            .then_with(|| (num(&a.item, "idx") as i64).cmp(&(num(&b.item, "idx") as i64)))
    });

    if group.is_empty() {
        return Ok(ReportResult {
            columns,
            result: lines.into_iter().map(|l| l.cells).collect(),
            ..ReportResult::default()
        });
    }

    let label_field = if group == "Item" { "invoice" } else { "item_code" };
    let display = |line: &Line| -> String {
        let pair = |code: &str, name: &str| {
            let (c, n) = (get(&line.cells, code), get(&line.cells, name));
            if !c.is_empty() && c != n {
                format!("{c}: {n}")
            } else {
                c.to_string()
            }
        };
        match group.as_str() {
            "Item" => pair("item_code", "item_name"),
            "Customer" => pair("customer", "customer_name"),
            "Supplier" => pair("supplier", "supplier_name"),
            _ => group_value(line),
        }
    };
    let grand_total: f64 = lines.iter().map(|l| l.total).sum();
    let percent = |v: f64| {
        if grand_total != 0.0 {
            v / grand_total * 100.0
        } else {
            0.0
        }
    };
    let mut result = Vec::new();
    let mut grand = Totals::default();
    let mut current: Option<(String, String, Totals)> = None;
    for mut line in lines {
        let value = group_value(&line);
        if current.as_ref().is_some_and(|(v, _, _)| *v != value) {
            if let Some((_, label, totals)) = current.take() {
                result.push(totals.row(label_field, &label));
                result.push(Row::new());
                grand.add(&totals);
            }
        }
        line.cells
            .insert("percent_gt".into(), number(percent(line.total)));
        let label = display(&line);
        let entry = current.get_or_insert_with(|| (value, label, Totals::default()));
        entry.2.add(&Totals::of(&line.cells, &keys));
        result.push(line.cells);
    }
    if let Some((_, label, mut totals)) = current {
        totals.percent = percent(totals.total);
        result.push(totals.row(label_field, &label));
        result.push(Row::new());
        grand.add(&totals);
        result.push(grand.row(label_field, "Total"));
    }
    Ok(ReportResult {
        columns,
        result,
        skip_total_row: true,
        ..ReportResult::default()
    })
}
