//! Sales Register (ACC-07-048) dan Purchase Register (ACC-07-043).
//!
//! Belum: `include_payments` dan kolom tambahan dari laporan turunan.

use std::collections::{BTreeMap, HashMap, HashSet};

use erp_accounts_core::general_ledger::dimension_fields;
use frappe_core::meta::serde_json::Value;
use frappe_core::report::{Column, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result};

use super::ledger::{column, visible};
use super::{company_currency, date, get, list, num, number, on, throw, validate_date_range, with_children};
use crate::common::Money;

/// Perbedaan sisi penjualan dan pembelian.
struct Side {
    sales: bool,
    invoice: &'static str,
    item: &'static str,
    taxes: &'static str,
    party_type: &'static str,
    party: &'static str,
    party_account: &'static str,
    account: &'static str,
    order: &'static str,
    delivery: &'static str,
    order_item: &'static str,
    delivery_item: &'static str,
    delivery_item_link: &'static str,
}

const SALES: Side = Side {
    sales: true,
    invoice: "Sales Invoice",
    item: "Sales Invoice Item",
    taxes: "Sales Taxes and Charges",
    party_type: "Customer",
    party: "customer",
    party_account: "debit_to",
    account: "income_account",
    order: "sales_order",
    delivery: "delivery_note",
    order_item: "so_detail",
    delivery_item: "Delivery Note Item",
    delivery_item_link: "so_detail",
};

const PURCHASE: Side = Side {
    sales: false,
    invoice: "Purchase Invoice",
    item: "Purchase Invoice Item",
    taxes: "Purchase Taxes and Charges",
    party_type: "Supplier",
    party: "supplier",
    party_account: "credit_to",
    account: "expense_account",
    order: "purchase_order",
    delivery: "purchase_receipt",
    order_item: "po_detail",
    delivery_item: "Purchase Receipt Item",
    delivery_item_link: "purchase_order_item",
};

pub fn sales_register(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    execute(ctx, filters, &SALES)
}

pub fn purchase_register(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    execute(ctx, filters, &PURCHASE)
}

/// Baris anak per induk.
fn children(ctx: &mut Ctx<'_>, doctype: &str, parenttype: &str) -> Result<HashMap<String, Vec<Row>>> {
    let mut out: HashMap<String, Vec<Row>> = HashMap::new();
    if !ctx.registry.has(doctype) {
        return Ok(out);
    }
    for row in ctx
        .store
        .find(doctype, &[("parenttype", Value::from(parenttype))])?
    {
        out.entry(get(&row, "parent").to_string()).or_default().push(row);
    }
    for rows in out.values_mut() {
        rows.sort_by_key(|r| r.get("idx").map_or(0, |v| frappe_core::num::cint(v, 0)));
    }
    Ok(out)
}

/// Faktur tersubmit yang lolos saringan, urut tanggal posting naik lalu nama turun.
fn invoices(
    ctx: &mut Ctx<'_>,
    filters: &Row,
    side: &Side,
    items: &HashMap<String, Vec<Row>>,
    payments: &HashMap<String, Vec<Row>>,
) -> Result<Vec<Row>> {
    let parties = list(filters, side.party);
    let group_field = if side.sales {
        "customer_group"
    } else {
        "supplier_group"
    };
    let group_type = if side.sales {
        "Customer Group"
    } else {
        "Supplier Group"
    };
    let groups = with_children(ctx, group_type, &list(filters, group_field))?;
    let suppliers: Option<HashSet<String>> = if side.sales || groups.is_empty() {
        None
    } else {
        Some(
            ctx.store
                .find("Supplier", &[])?
                .iter()
                .filter(|r| groups.iter().any(|g| g == get(r, group_field)))
                .map(|r| get(r, "name").to_string())
                .collect(),
        )
    };
    let mut child_filters: Vec<(&str, Vec<String>)> = Vec::new();
    for (field, doctype) in [
        ("cost_center", "Cost Center"),
        ("warehouse", "Warehouse"),
        ("item_group", "Item Group"),
        ("brand", "Brand"),
    ] {
        let wanted = list(filters, field);
        if wanted.is_empty() {
            continue;
        }
        let wanted = if field == "brand" {
            wanted
        } else {
            with_children(ctx, doctype, &wanted)?
        };
        child_filters.push((field, wanted));
    }
    let mut dimensions: Vec<(String, Vec<String>)> = Vec::new();
    for field in dimension_fields(ctx)? {
        let values = list(filters, &field);
        if !values.is_empty() && field != "cost_center" {
            dimensions.push((field, values));
        }
    }
    let modes = list(filters, "mode_of_payment");
    let (from, to) = (date(filters, "from_date"), date(filters, "to_date"));
    let company = get(filters, "company");
    let within = |values: &[String], v: &str| values.is_empty() || values.iter().any(|x| x == v);
    let rows = ctx.store.find(side.invoice, &[("docstatus", Value::from(1))])?;
    let mut rows: Vec<Row> = visible(ctx, side.invoice, rows)?
        .into_iter()
        .filter(|r| {
            let name = get(r, "name");
            let posting = date(r, "posting_date");
            (company.is_empty() || get(r, "company") == company)
                && from.is_none_or(|f| posting.is_some_and(|d| d >= f))
                && to.is_none_or(|t| posting.is_some_and(|d| d <= t))
                && within(&parties, get(r, side.party))
                && (!side.sales || within(&groups, get(r, group_field)))
                && suppliers.as_ref().is_none_or(|s| s.contains(get(r, side.party)))
                && (get(filters, "owner").is_empty() || get(r, "owner") == get(filters, "owner"))
                && (modes.is_empty()
                    || if side.sales {
                        payments
                            .get(name)
                            .is_some_and(|p| p.iter().any(|p| within(&modes, get(p, "mode_of_payment"))))
                    } else {
                        within(&modes, get(r, "mode_of_payment"))
                    })
                && (child_filters.is_empty()
                    || items.get(name).is_some_and(|rows| {
                        rows.iter().any(|item| {
                            child_filters
                                .iter()
                                .all(|(field, values)| within(values, get(item, field)))
                        })
                    }))
                && dimensions
                    .iter()
                    .all(|(field, values)| within(values, get(r, field)))
        })
        .collect();
    rows.sort_by(|a, b| {
        date(a, "posting_date")
            .cmp(&date(b, "posting_date"))
            .then_with(|| get(b, "name").cmp(get(a, "name")))
    });
    Ok(rows)
}

fn scrub(account: &str) -> String {
    account.replace([' ', '-'], "_").to_lowercase()
}

fn sorted_accounts(found: impl Iterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = found.filter(|a| !a.is_empty()).collect();
    out.sort_by_key(|a| (a.to_lowercase(), a.clone()));
    out.dedup();
    out
}

/// Nilai unik berurutan dari kemunculannya.
fn unique<'r>(values: impl Iterator<Item = &'r str>) -> Vec<&'r str> {
    let mut out: Vec<&str> = Vec::new();
    for value in values {
        if !value.is_empty() && !out.contains(&value) {
            out.push(value);
        }
    }
    out
}

fn base_columns(side: &Side) -> Vec<Column> {
    let link = |f: &str, label: &str, options: &str, width: u32| column(f, label, "Link", options, width);
    let mut out = vec![
        link("voucher_type", "Voucher Type", "DocType", 120),
        column("voucher_no", "Voucher", "Dynamic Link", "voucher_type", 120),
        column("posting_date", "Posting Date", "Date", "", 80),
    ];
    if side.sales {
        out.extend([
            link("customer", "Customer", "Customer", 120),
            column("customer_name", "Customer Name", "Data", "", 120),
            link("customer_group", "Customer Group", "Customer Group", 120),
            link("territory", "Territory", "Territory", 80),
            column("tax_id", "Tax Id", "Data", "", 80),
            link("receivable_account", "Receivable Account", "Account", 100),
            column("mode_of_payment", "Mode Of Payment", "Data", "", 120),
            link("project", "Project", "Project", 80),
            link("owner", "Owner", "User", 100),
            link("sales_order", "Sales Order", "Sales Order", 100),
            link("delivery_note", "Delivery Note", "Delivery Note", 100),
            link("cost_center", "Cost Center", "Cost Center", 100),
            link("warehouse", "Warehouse", "Warehouse", 100),
            column("currency", "Currency", "Data", "", 80),
        ]);
    } else {
        out.extend([
            link("supplier_id", "Supplier", "Supplier", 120),
            column("supplier_name", "Supplier Name", "Data", "", 120),
            link("supplier_group", "Supplier Group", "Supplier Group", 120),
            column("tax_id", "Tax Id", "Data", "", 80),
            link("payable_account", "Payable Account", "Account", 100),
            column("mode_of_payment", "Mode Of Payment", "Data", "", 80),
            link("project", "Project", "Project", 80),
            column("bill_no", "Bill No", "Data", "", 120),
            column("bill_date", "Bill Date", "Date", "", 80),
            link("purchase_order", "Purchase Order", "Purchase Order", 100),
            link("purchase_receipt", "Purchase Receipt", "Purchase Receipt", 100),
            column("currency", "Currency", "Data", "", 80),
        ]);
    }
    out
}

fn execute(ctx: &mut Ctx<'_>, filters: &Row, side: &Side) -> Result<ReportResult> {
    validate_date_range(filters)?;
    if on(filters, "include_payments") {
        if get(filters, side.party).is_empty() {
            return throw(format!("Please select a {} for fetching payments.", side.party));
        }
        return throw("Including payments in the register is not supported yet");
    }
    let items = children(ctx, side.item, side.invoice)?;
    let payments = if side.sales {
        children(ctx, "Sales Invoice Payment", side.invoice)?
    } else {
        HashMap::new()
    };
    let found = invoices(ctx, filters, side, &items, &payments)?;
    if found.is_empty() {
        return Ok(ReportResult {
            columns: base_columns(side),
            ..ReportResult::default()
        });
    }
    let taxes = children(ctx, side.taxes, side.invoice)?;
    let money = Money::of(ctx);
    let currency = company_currency(ctx, get(filters, "company"))?;

    let listed = |map: &HashMap<String, Vec<Row>>| -> Vec<Row> {
        found
            .iter()
            .filter_map(|inv| map.get(get(inv, "name")))
            .flatten()
            .cloned()
            .collect()
    };
    let accounts = sorted_accounts(listed(&items).iter().map(|r| get(r, side.account).to_string()));
    let counted = |r: &Row| side.sales || matches!(get(r, "category"), "Total" | "Valuation and Total");
    let tax_accounts = sorted_accounts(
        listed(&taxes)
            .iter()
            .filter(|r| counted(r))
            .map(|r| get(r, "account_head").to_string()),
    );
    let internal = if side.sales {
        "is_internal_customer"
    } else {
        "is_internal_supplier"
    };
    let unrealized = sorted_accounts(
        found
            .iter()
            .filter(|r| on(r, internal))
            .map(|r| get(r, "unrealized_profit_loss_account").to_string()),
    );

    // Penerimaan/pengiriman per baris order.
    let mut deliveries: HashMap<String, Vec<String>> = HashMap::new();
    if ctx.registry.has(side.delivery_item) {
        for row in ctx
            .store
            .find(side.delivery_item, &[("docstatus", Value::from(1))])?
        {
            let order_item = get(&row, side.delivery_item_link).to_string();
            let parent = get(&row, "parent").to_string();
            let entry = deliveries.entry(order_item).or_default();
            if !entry.contains(&parent) {
                entry.push(parent);
            }
        }
    }
    let party_master: HashMap<String, Row> = if ctx.registry.has(side.party_type) {
        ctx.store
            .find(side.party_type, &[])?
            .into_iter()
            .map(|r| (get(&r, "name").to_string(), r))
            .collect()
    } else {
        HashMap::new()
    };

    let empty: Vec<Row> = Vec::new();
    let master_empty = Row::new();
    let mut result = Vec::new();
    for inv in &found {
        let name = get(inv, "name");
        let lines = items.get(name).unwrap_or(&empty);
        let master = party_master.get(get(inv, side.party)).unwrap_or(&master_empty);
        let same_company = on(inv, internal) && get(inv, "company") == get(inv, "represents_company");
        let orders = unique(lines.iter().map(|r| get(r, side.order)));
        let mut delivered: Vec<&str> = Vec::new();
        for line in lines {
            let direct = get(line, side.delivery);
            if !direct.is_empty() {
                delivered = vec![direct];
                break;
            }
            let linked = !side.sales || !get(line, side.order).is_empty();
            if let Some(found) = deliveries
                .get(get(line, side.order_item))
                .filter(|_| linked && !get(line, side.order_item).is_empty())
            {
                delivered = found.iter().map(String::as_str).collect();
                break;
            }
        }

        let mut row = Row::new();
        let mut put = |key: &str, value: Value| {
            row.insert(key.into(), value);
        };
        let text = |value: &str| Value::from(value);
        put("voucher_type", text(side.invoice));
        put("voucher_no", text(name));
        put("posting_date", text(get(inv, "posting_date")));
        put(side.order, Value::from(orders.join(", ")));
        put(side.delivery, Value::from(delivered.join(", ")));
        put("tax_id", text(get(master, "tax_id")));
        put("remarks", text(get(inv, "remarks")));
        put("currency", text(&currency));
        if side.sales {
            put("customer", text(get(inv, "customer")));
            put("customer_name", text(get(inv, "customer_name")));
            put("customer_group", text(get(master, "customer_group")));
            put("territory", text(get(master, "territory")));
            put("receivable_account", text(get(inv, side.party_account)));
            let modes = unique(
                payments
                    .get(name)
                    .unwrap_or(&empty)
                    .iter()
                    .map(|p| get(p, "mode_of_payment")),
            );
            put("mode_of_payment", Value::from(modes.join(", ")));
            put("project", text(get(inv, "project")));
            put("owner", text(get(inv, "owner")));
            let centers = unique(lines.iter().map(|r| get(r, "cost_center")));
            let warehouses = unique(lines.iter().map(|r| get(r, "warehouse")));
            put("cost_center", Value::from(centers.join(", ")));
            put("warehouse", Value::from(warehouses.join(", ")));
        } else {
            put("supplier_id", text(get(inv, "supplier")));
            put("supplier_name", text(get(inv, "supplier_name")));
            put("supplier_group", text(get(master, "supplier_group")));
            put("payable_account", text(get(inv, side.party_account)));
            put("mode_of_payment", text(get(inv, "mode_of_payment")));
            put(
                "project",
                Value::from(unique(lines.iter().map(|r| get(r, "project"))).join(", ")),
            );
            put("bill_no", text(get(inv, "bill_no")));
            put("bill_date", text(get(inv, "bill_date")));
        }

        // Nilai per akun pendapatan/beban, termasuk pajak yang memakai akun yang sama.
        let mut by_account: BTreeMap<&str, f64> = BTreeMap::new();
        for line in lines {
            *by_account.entry(get(line, side.account)).or_default() += num(line, "base_net_amount");
        }
        let mut by_tax: BTreeMap<&str, f64> = BTreeMap::new();
        for tax in taxes.get(name).unwrap_or(&empty).iter().filter(|r| counted(r)) {
            let mut amount = num(tax, "base_tax_amount_after_discount_amount");
            if !side.sales && get(tax, "add_deduct_tax") == "Deduct" {
                amount = -amount;
            }
            let head = get(tax, "account_head");
            if accounts.iter().any(|a| a == head) {
                *by_account.entry(head).or_default() += amount;
            } else {
                *by_tax.entry(head).or_default() += amount;
            }
        }
        let mut net = 0.0;
        for account in &accounts {
            let amount = if same_company {
                0.0
            } else {
                by_account.get(account.as_str()).copied().unwrap_or(0.0)
            };
            net += amount;
            put(&scrub(account), number(amount));
        }
        for account in &unrealized {
            let amount = if same_company && get(inv, "unrealized_profit_loss_account") == account {
                num(inv, "base_net_total")
            } else {
                0.0
            };
            put(&scrub(&format!("{account}_unrealized")), number(amount));
        }
        let net = if net == 0.0 {
            num(inv, "base_net_total")
        } else {
            net
        };
        put("net_total", number(net));
        let mut total_tax = 0.0;
        for account in tax_accounts.iter().filter(|a| !accounts.contains(a)) {
            let mut amount = by_tax.get(account.as_str()).copied().unwrap_or(0.0);
            if side.sales {
                amount = money.flt(amount);
            }
            total_tax += amount;
            put(&scrub(account), number(amount));
        }
        put(
            if side.sales { "tax_total" } else { "total_tax" },
            number(total_tax),
        );
        let grand = num(inv, "base_grand_total");
        put("grand_total", number(grand));
        put("rounded_total", number(num(inv, "base_rounded_total")));
        let posted = if num(inv, "base_rounding_adjustment") != 0.0 && num(inv, "base_rounded_total") != 0.0 {
            num(inv, "base_rounded_total")
        } else {
            grand
        };
        let outstanding = if get(inv, "party_account_currency") == currency {
            num(inv, "outstanding_amount")
        } else {
            let rate = num(inv, "conversion_rate");
            num(inv, "outstanding_amount") * if rate == 0.0 { 1.0 } else { rate }
        };
        put("outstanding_amount", number(money.flt(outstanding)));
        if side.sales {
            let mut credit = num(inv, "loyalty_amount");
            if on(inv, "is_pos") {
                credit += num(inv, "base_paid_amount")
                    - num(inv, "base_change_amount")
                    - num(inv, "base_change_adjustment")
                    + num(inv, "base_write_off_amount");
            }
            put("debit", number(posted));
            put("credit", number(credit));
        } else {
            let mut debit = num(inv, "base_write_off_amount");
            if on(inv, "is_paid") {
                debit += num(inv, "base_paid_amount");
            }
            put("debit", number(debit));
            put("credit", number(if same_company { 0.0 } else { posted }));
        }
        result.push(row);
    }

    let mut columns = base_columns(side);
    let money_column = |f: &str, label: &str| column(f, label, "Currency", "currency", 120);
    for account in &accounts {
        columns.push(money_column(&scrub(account), account));
    }
    for account in &unrealized {
        columns.push(money_column(&scrub(&format!("{account}_unrealized")), account));
    }
    let tax_columns: Vec<Column> = tax_accounts
        .iter()
        .filter(|a| !accounts.contains(a))
        .map(|a| money_column(&scrub(a), a))
        .collect();
    if side.sales {
        columns.extend(tax_columns);
        columns.push(money_column("net_total", "Net Total"));
        columns.push(money_column("tax_total", "Tax Total"));
    } else {
        columns.push(money_column("net_total", "Net Total"));
        columns.extend(tax_columns);
        columns.push(money_column("total_tax", "Total Tax"));
    }
    columns.extend([
        money_column("grand_total", "Grand Total"),
        money_column("rounded_total", "Rounded Total"),
        money_column("outstanding_amount", "Outstanding Amount"),
        column("remarks", "Remarks", "Data", "", 150),
    ]);
    Ok(ReportResult {
        columns,
        result,
        ..ReportResult::default()
    })
}
