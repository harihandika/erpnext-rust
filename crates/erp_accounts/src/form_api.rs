//! Endpoint kecil pendukung form: Sales Invoice (mode pembayaran, program loyalitas, antar company,
//! diskonto), Payment Request (pencarian), saldo akun, dan dimensi paket langganan.
//!
//! Belum: alamat (butuh render Address Template), `get_coa` (butuh berkas bagan akun), dimensi akuntansi
//! tambahan, dan cek pembayaran di luar jadwal pada `get_available_payment_schedules`.

use std::collections::BTreeMap;

use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::method::Method;
use frappe_core::store::Row;
use frappe_core::{Ctx, Perm, Registry, Result, permissions, single};

use crate::SalesInvoice;
use crate::common::{doc_arg, flag, float, json as number, require, row_of, s, set, text, throw};
use crate::payment_mapper::child_rows;

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)))
}

fn day(row: &Row, key: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text(row, key).get(..10)?, "%Y-%m-%d").ok()
}

/// Akun kas/bank Mode of Payment di company.
fn mode_account(ctx: &mut Ctx<'_>, mode: &str, company: &str) -> Result<String> {
    let account = child_rows(ctx, "Mode of Payment Account", mode, "accounts")?
        .iter()
        .find(|r| text(r, "company") == company)
        .map(|r| text(r, "default_account").to_string())
        .filter(|a| !a.is_empty());
    let Some(account) = account else {
        return throw(format!(
            "Please set default Cash or Bank account in Mode of Payment {mode}"
        ));
    };
    Ok(account)
}

/// `update_multi_mode_option`: baris pembayaran disusun ulang dari POS Profile.
fn reset_mode_of_payments(ctx: &mut Ctx<'_>, invoice: &mut SalesInvoice) -> Result<()> {
    let Some(profile) = set(&invoice.pos_profile).map(str::to_string) else {
        return Ok(());
    };
    let company = s(&invoice.company).to_string();
    let mut payments = Vec::new();
    for row in child_rows(ctx, "POS Payment Method", &profile, "payments")? {
        let mode = text(&row, "mode_of_payment");
        let account = mode_account(ctx, mode, &company)?;
        let kind = row_of(ctx, "Mode of Payment", mode)?;
        payments.push(serde_json::from_value(json!({
            "default": row.get("default"), "mode_of_payment": mode, "account": account,
            "type": kind.get("type"),
        }))?);
    }
    invoice.payments = payments;
    invoice.paid_amount = 0.into();
    Ok(())
}

/// Nama grup dan seluruh leluhurnya.
fn lineage(ctx: &mut Ctx<'_>, doctype: &str, parent_field: &str, name: &str) -> Result<Vec<String>> {
    let mut chain = Vec::new();
    let mut current = name.to_string();
    while !current.is_empty() && !chain.contains(&current) {
        let next = text(&row_of(ctx, doctype, &current)?, parent_field).to_string();
        chain.push(current);
        current = next;
    }
    Ok(chain)
}

/// `get_loyalty_programs`: program pelanggan, atau yang boleh diikutinya otomatis.
pub fn loyalty_programs(ctx: &mut Ctx<'_>, customer: &str) -> Result<Vec<String>> {
    require(ctx, "Customer", Perm::Read, customer)?;
    let doc = row_of(ctx, "Customer", customer)?;
    let own = text(&doc, "loyalty_program");
    if !own.is_empty() {
        return Ok(vec![own.to_string()]);
    }
    let groups = lineage(
        ctx,
        "Customer Group",
        "parent_customer_group",
        text(&doc, "customer_group"),
    )?;
    let territories = lineage(ctx, "Territory", "parent_territory", text(&doc, "territory"))?;
    let today = ctx.now().date();
    let filters = [("auto_opt_in", Value::from(1))];
    let mut out = Vec::new();
    for program in ctx.store.find("Loyalty Program", &filters)? {
        let started = day(&program, "from_date").is_some_and(|d| d <= today);
        let open = day(&program, "to_date").is_none_or(|d| d >= today);
        let fits = |wanted: &str, chain: &[String]| wanted.is_empty() || chain.iter().any(|g| g == wanted);
        if started
            && open
            && fits(text(&program, "customer_group"), &groups)
            && fits(text(&program, "customer_territory"), &territories)
        {
            out.push(text(&program, "name").to_string());
        }
    }
    Ok(out)
}

/// `get_received_items`: qty stok yang sudah diterima company lawan, per baris dokumen asal.
pub fn received_items(ctx: &mut Ctx<'_>, args: &Row) -> Result<BTreeMap<String, f64>> {
    let (name, doctype) = (text(args, "reference_name"), text(args, "doctype"));
    let (field, source, item_field) = match doctype {
        "Purchase Invoice" => (
            "inter_company_invoice_reference",
            "Sales Invoice",
            "sales_invoice_item",
        ),
        "Purchase Order" => ("inter_company_order_reference", "Sales Order", "sales_order_item"),
        "Sales Order" => (
            "inter_company_order_reference",
            "Purchase Order",
            "purchase_order_item",
        ),
        _ => return throw(format!("Invalid doctype {doctype}")),
    };
    require(ctx, source, Perm::Read, name)?;
    if text(args, "reference_fieldname") != item_field {
        return throw(format!("Invalid field {}", text(args, "reference_fieldname")));
    }
    let filters = [(field, Value::from(name)), ("docstatus", Value::from(1))];
    let mut parents = ctx.store.find(doctype, &filters)?;
    if doctype == "Purchase Invoice" {
        let mut returns = Vec::new();
        for parent in &parents {
            let filters = [
                ("return_against", Value::from(text(parent, "name"))),
                ("docstatus", Value::from(1)),
            ];
            returns.extend(ctx.store.find(doctype, &filters)?);
        }
        parents.extend(returns);
    }
    let child = format!("{doctype} Item");
    let mut linked: BTreeMap<String, String> = BTreeMap::new();
    let mut out: BTreeMap<String, f64> = BTreeMap::new();
    for parent in &parents {
        let filters = [("parent", Value::from(text(parent, "name")))];
        for item in ctx.store.find(&child, &filters)? {
            let mut key = text(&item, item_field).to_string();
            if key.is_empty() {
                // baris retur hanya menunjuk baris invoice yang diretur
                key = linked
                    .get(text(&item, "purchase_invoice_item"))
                    .cloned()
                    .unwrap_or_default();
            } else {
                linked.insert(text(&item, "name").to_string(), key.clone());
            }
            if !key.is_empty() {
                *out.entry(key).or_default() += num(&item, "stock_qty");
            }
        }
    }
    Ok(out)
}

/// Tahun buku company, terbaru lebih dulu: (nama, awal, akhir).
fn fiscal_years(ctx: &mut Ctx<'_>, company: &str) -> Result<Vec<(String, NaiveDate, NaiveDate)>> {
    let mut out = Vec::new();
    for year in ctx.store.find("Fiscal Year", &[])? {
        if flag(&year, "disabled") {
            continue;
        }
        let name = text(&year, "name").to_string();
        let filters = [("parent", Value::from(name.as_str()))];
        let companies = ctx.store.find("Fiscal Year Company", &filters)?;
        if !company.is_empty()
            && !companies.is_empty()
            && !companies.iter().any(|c| text(c, "company") == company)
        {
            continue;
        }
        if let (Some(start), Some(end)) = (day(&year, "year_start_date"), day(&year, "year_end_date")) {
            out.push((name, start, end));
        }
    }
    out.sort_by_key(|(_, start, _)| std::cmp::Reverse(*start));
    Ok(out)
}

/// Saldo (mata uang company, mata uang akun) semua akun company; akun grup menjumlahkan anaknya.
type Balances = BTreeMap<String, (f64, f64)>;

fn account_balances(
    ctx: &mut Ctx<'_>,
    company: &str,
    finance_book: &str,
    profit_and_loss_from: Option<NaiveDate>,
) -> Result<(Vec<Row>, Balances)> {
    let mut accounts = permissions::get_list(ctx, "Account", &[("company", Value::from(company))])?;
    accounts.sort_by_key(|a| frappe_core::num::cint(a.get("lft").unwrap_or(&Value::Null), 0));
    let restricted: BTreeMap<String, bool> = accounts
        .iter()
        .map(|a| {
            (
                text(a, "name").to_string(),
                text(a, "report_type") == "Profit and Loss",
            )
        })
        .collect();
    let mut totals = Balances::new();
    let filters = [
        ("company", Value::from(company)),
        ("is_cancelled", Value::from(0)),
    ];
    for entry in ctx.store.find("GL Entry", &filters)? {
        let book = text(&entry, "finance_book");
        if !book.is_empty() && book != finance_book {
            continue;
        }
        let account = text(&entry, "account");
        let Some(profit_and_loss) = restricted.get(account) else {
            continue;
        };
        if *profit_and_loss
            && profit_and_loss_from.is_some_and(|from| day(&entry, "posting_date").is_none_or(|d| d < from))
        {
            continue;
        }
        let total = totals.entry(account.to_string()).or_default();
        total.0 += num(&entry, "debit") - num(&entry, "credit");
        total.1 += num(&entry, "debit_in_account_currency") - num(&entry, "credit_in_account_currency");
    }
    for account in accounts.iter().rev() {
        let parent = text(account, "parent_account");
        if !parent.is_empty() {
            let amount = totals.get(text(account, "name")).map_or(0.0, |t| t.0);
            totals.entry(parent.to_string()).or_default().0 += amount;
        }
    }
    Ok((accounts, totals))
}

/// `get_account_balances_coa`.
fn balances_of_chart(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let company = text(args, "company");
    let details = row_of(ctx, "Company", company)?;
    let currency = text(&details, "default_currency");
    let book = if flag(args, "include_default_fb_balances") {
        text(&details, "default_finance_book")
    } else {
        ""
    };
    let (accounts, totals) = account_balances(ctx, company, book, None)?;
    let rows: Vec<Value> = accounts
        .iter()
        .map(|a| {
            let (base, own) = totals.get(text(a, "name")).copied().unwrap_or_default();
            json!({
                "value": a.get("name"), "company_currency": currency, "balance": number(base),
                "account_currency": a.get("account_currency"), "balance_in_account_currency": number(own),
            })
        })
        .collect();
    Ok(Value::from(rows))
}

/// `get_account_balances`: akun laba rugi hanya tahun buku berjalan (`get_balance_on`).
fn balances_of(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let mut wanted = match args.get("accounts") {
        Some(Value::String(text)) => serde_json::from_str::<Value>(text)?,
        Some(other) => other.clone(),
        None => Value::Null,
    };
    let Some(rows) = wanted.as_array_mut() else {
        return Ok(Value::from(Vec::<Value>::new()));
    };
    let company = text(args, "company");
    let details = row_of(ctx, "Company", company)?;
    let currency = text(&details, "default_currency");
    let today = ctx.now().date();
    let start = fiscal_years(ctx, company)?
        .into_iter()
        .find(|(_, start, end)| *start <= today && today <= *end)
        .map(|(_, start, _)| start);
    let (_, totals) = account_balances(ctx, company, text(args, "finance_book"), start)?;
    for row in rows.iter_mut().filter_map(Value::as_object_mut) {
        let name = row.get("value").and_then(Value::as_str).unwrap_or("");
        let (base, own) = totals.get(name).copied().unwrap_or_default();
        let foreign = row
            .get("account_currency")
            .and_then(Value::as_str)
            .is_some_and(|c| !c.is_empty() && c != currency);
        row.insert("company_currency".into(), Value::from(currency));
        row.insert("balance".into(), number(base));
        if foreign {
            row.insert("balance_in_account_currency".into(), number(own));
        }
    }
    Ok(wanted)
}

const DEFAULT_MESSAGE_GREETING: &str = r#"{% set contact = doc.contact_display or payment_request.party_name %}
<p>{% if contact %}{{ _("Dear {0},").format(contact) | e }}{% else %}{{ _("Hello,") }}{% endif %}</p>"#;

const GATEWAY_BODY: &str = r#"<p>{{ _("Please pay {0} for {1} {2} online using the link below.").format(
	payment_request.get_formatted("grand_total"), _(doc.doctype), doc.name
) }}</p>
<p><a class="btn btn-primary" href="{{ payment_url }}">{{ _("Make Payment") }}</a></p>"#;

const BANK_BODY: &str = r#"<p>{{ _("Please transfer {0} for {1} {2} to the bank account below.").format(
	payment_request.get_formatted("grand_total"), _(doc.doctype), doc.name
) }}</p>
{{ bank_details }}
<p>{{ _("Please quote {0} as the payment reference, so we can match your payment.").format(doc.name) }}</p>"#;

const CLOSING: &str = r#"{% if doc.due_date and not payment_request.payment_reference %}
<p>{{ _("Due Date") }}: {{ doc.get_formatted("due_date") }}</p>
{% endif %}
<p>{{ _("If you have any questions, please get back to us.") }}</p>
<p>{{ _("Thank you for your business!") }}</p>"#;

/// `get_default_message`.
pub fn default_message(payment_gateway: &str) -> String {
    let body = if payment_gateway.is_empty() {
        BANK_BODY
    } else {
        GATEWAY_BODY
    };
    [DEFAULT_MESSAGE_GREETING, body, CLOSING].join("\n")
}

/// `get_subscription_details`: paket langganan dokumen.
fn subscription_details(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let (doctype, name) = (text(args, "reference_doctype"), text(args, "reference_name"));
    require(ctx, doctype, Perm::Read, name)?;
    let subscription = text(&row_of(ctx, doctype, name)?, "subscription").to_string();
    if subscription.is_empty() {
        return Ok(Value::from(Vec::<Value>::new()));
    }
    let plans: Vec<Value> = child_rows(ctx, "Subscription Plan Detail", &subscription, "plans")?
        .iter()
        .map(|p| json!({"plan": p.get("plan"), "qty": p.get("qty")}))
        .collect();
    Ok(Value::from(plans))
}

/// `get_available_payment_schedules`: termin yang belum punya Payment Request.
fn available_schedules(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let (doctype, name) = (text(args, "reference_doctype"), text(args, "reference_name"));
    require(ctx, doctype, Perm::Read, name)?;
    let filters = [
        ("parenttype", Value::from(doctype)),
        ("parent", Value::from(name)),
    ];
    let mut terms = ctx.store.find("Payment Schedule", &filters)?;
    terms.sort_by_key(|t| frappe_core::num::cint(t.get("idx").unwrap_or(&Value::Null), 0));
    if terms.len() < 2 {
        return Ok(Value::from(Vec::<Value>::new()));
    }
    let mut taken = Vec::new();
    let filters = [("reference_name", Value::from(name))];
    for request in ctx.store.find("Payment Request", &filters)? {
        if num(&request, "docstatus") == 2.0 {
            continue;
        }
        let rows = child_rows(
            ctx,
            "Payment Reference",
            text(&request, "name"),
            "payment_reference",
        )?;
        taken.extend(rows.iter().map(|r| text(r, "payment_schedule").to_string()));
    }
    let out: Vec<Value> = terms
        .into_iter()
        .filter(|t| !taken.iter().any(|n| n == text(t, "name")) && num(t, "outstanding") > 0.0)
        .map(|mut t| {
            let amount = t.get("outstanding").cloned().unwrap_or(Value::Null);
            t.insert("payment_amount".into(), amount);
            json!(t)
        })
        .collect();
    Ok(Value::from(out))
}

/// Potongan halaman hasil pencarian link (`start`, `page_len`).
fn page(args: &Row, rows: Vec<Value>) -> Value {
    let start = num(args, "start").max(0.0) as usize;
    let len = match num(args, "page_len") as usize {
        0 => 20,
        len => len,
    };
    Value::from(rows.into_iter().skip(start).take(len).collect::<Vec<_>>())
}

fn matches(value: &str, search: &str) -> bool {
    value.to_lowercase().contains(&search.to_lowercase())
}

/// `get_bank_account_query`: rekening company atau milik pihak.
fn bank_accounts(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let filters = crate::common::object_arg(args, "filters")?;
    let (company, kind, party) = (
        text(&filters, "company"),
        text(&filters, "party_type"),
        text(&filters, "party"),
    );
    if company.is_empty() && (kind.is_empty() || party.is_empty()) {
        return Ok(Value::from(Vec::<Value>::new()));
    }
    let field = match text(args, "searchfield") {
        "" => "name",
        field => field,
    };
    if !matches!(field, "name" | "account_name" | "bank" | "account") {
        return throw("Invalid search field");
    }
    let mut found = permissions::get_list(ctx, "Bank Account", &[("disabled", Value::from(0))])?;
    found.sort_by(|a, b| text(a, "name").cmp(text(b, "name")));
    let rows = found
        .iter()
        .filter(|r| {
            let own = flag(r, "is_company_account");
            (own && !company.is_empty() && text(r, "company") == company)
                || (!own && !party.is_empty() && text(r, "party_type") == kind && text(r, "party") == party)
        })
        .filter(|r| matches(text(r, field), text(args, "txt")))
        .map(|r| json!([r.get("name"), r.get("bank"), r.get("account")]))
        .collect();
    Ok(page(args, rows))
}

/// `get_payment_account`: akun pada Payment Gateway.
fn gateway_accounts(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    require(ctx, "Payment Gateway", Perm::Read, "")?;
    let filters = crate::common::object_arg(args, "filters")?;
    let gateway = text(&filters, "payment_gateway");
    if gateway.is_empty() {
        return Ok(Value::from(Vec::<Value>::new()));
    }
    let company = text(&filters, "company");
    let rows = child_rows(ctx, "Payment Gateway Account", gateway, "accounts")?
        .iter()
        .filter(|r| company.is_empty() || text(r, "company") == company)
        .filter(|r| matches(text(r, "payment_account"), text(args, "txt")))
        .map(|r| json!([r.get("payment_account")]))
        .collect();
    Ok(page(args, rows))
}

/// `get_open_payment_requests_query` (permintaan dari order yang ditagih belum ikut).
fn open_requests(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let filters = crate::common::object_arg(args, "filters")?;
    let (doctype, name) = (
        text(&filters, "reference_doctype"),
        text(&filters, "reference_name"),
    );
    if doctype.is_empty() || name.is_empty() {
        return Ok(Value::from(Vec::<Value>::new()));
    }
    let wanted = [
        ("reference_doctype", Value::from(doctype)),
        ("reference_name", Value::from(name)),
        ("docstatus", Value::from(1)),
    ];
    let mut found = permissions::get_list(ctx, "Payment Request", &wanted)?;
    found.sort_by_key(|r| (day(r, "transaction_date"), text(r, "creation").to_string()));
    let rows = found
        .iter()
        .filter(|r| text(r, "status") != "Paid" && num(r, "outstanding_amount") > 0.0)
        .filter(|r| matches(text(r, "name"), text(args, "txt")))
        .map(|r| {
            json!([
                r.get("name"),
                format!("Against: {doctype} {name}"),
                format!("Grand Total: {}", num(r, "grand_total")),
                format!("Outstanding Amount: {}", num(r, "outstanding_amount")),
            ])
        })
        .collect();
    Ok(page(args, rows))
}

/// `get_plan_dimensions`: cost center paket, atau bawaan item di company.
fn plan_dimensions(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let name = text(args, "plan");
    require(ctx, "Subscription Plan", Perm::Read, name)?;
    let plan = row_of(ctx, "Subscription Plan", name)?;
    let mut center = text(&plan, "cost_center").to_string();
    let company = text(args, "company");
    if center.is_empty() && !company.is_empty() {
        let item = text(&plan, "item");
        if let Some(defaults) = child_rows(ctx, "Item Default", item, "item_defaults")?
            .iter()
            .find(|r| text(r, "company") == company)
        {
            let selling = text(defaults, "selling_cost_center");
            let buying = text(defaults, "buying_cost_center");
            let (first, second) = if text(args, "party_type") == "Supplier" {
                (buying, selling)
            } else {
                (selling, buying)
            };
            center = if first.is_empty() { second } else { first }.to_string();
        }
    }
    Ok(if center.is_empty() {
        json!({})
    } else {
        json!({"cost_center": center})
    })
}

pub fn register(reg: &mut Registry) {
    let si = |name: &str| format!("erpnext.accounts.doctype.sales_invoice.sales_invoice.{name}");
    reg.whitelist(
        &si("get_bank_cash_account"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let (mode, company) = (text(&args, "mode_of_payment"), text(&args, "company"));
            require(ctx, "Company", Perm::Read, company)?;
            Ok(json!({"account": mode_account(ctx, mode, company)?}))
        }),
    );
    reg.whitelist(
        &si("get_loyalty_programs"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            Ok(json!(loyalty_programs(ctx, text(&args, "customer"))?))
        }),
    );
    reg.whitelist(
        &si("is_auto_fetch_timesheet_enabled"),
        Method::new(|ctx: &mut Ctx<'_>, _: Row| {
            require(ctx, "Sales Invoice", Perm::Read, "")?;
            if !ctx.registry.has("Projects Settings") {
                return Ok(Value::from(0));
            }
            single::get_value(ctx, "Projects Settings", "fetch_timesheet_in_sales_invoice")
        }),
    );
    for name in ["set_account_for_mode_of_payment", "reset_mode_of_payments"] {
        reg.whitelist(
            &si(name),
            Method::new(move |ctx: &mut Ctx<'_>, args: Row| {
                require(ctx, "Sales Invoice", Perm::Write, "")?;
                let mut invoice: SalesInvoice =
                    serde_json::from_value(Value::Object(doc_arg(&args)?.into_iter().collect()))?;
                if name == "reset_mode_of_payments" {
                    reset_mode_of_payments(ctx, &mut invoice)?;
                } else {
                    let company = s(&invoice.company).to_string();
                    for payment in &mut invoice.payments {
                        let mode = s(&payment.mode_of_payment);
                        payment.account = Some(mode_account(ctx, mode, &company)?);
                    }
                }
                Ok(serde_json::to_value(invoice)?)
            }),
        );
    }
    let mapper = |name: &str| format!("erpnext.accounts.doctype.sales_invoice.mapper.{name}");
    reg.whitelist(
        &mapper("get_received_items"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let found = received_items(ctx, &args)?;
            Ok(Value::Object(
                found.into_iter().map(|(k, v)| (k, number(v))).collect(),
            ))
        }),
    );
    reg.whitelist(
        &mapper("create_invoice_discounting"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let name = text(&args, "source_name");
            require(ctx, "Sales Invoice", Perm::Read, name)?;
            require(ctx, "Invoice Discounting", Perm::Create, "")?;
            let invoice = row_of(ctx, "Sales Invoice", name)?;
            Ok(json!({
                "doctype": "Invoice Discounting", "company": invoice.get("company"),
                "invoices": [{
                    "sales_invoice": name, "customer": invoice.get("customer"),
                    "posting_date": invoice.get("posting_date"),
                    "outstanding_amount": invoice.get("outstanding_amount"),
                }],
            }))
        }),
    );
    reg.whitelist(
        "erpnext.accounts.doctype.journal_entry.mapper.make_inter_company_journal_entry",
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            require(ctx, "Journal Entry", Perm::Create, "")?;
            Ok(json!({
                "doctype": "Journal Entry", "voucher_type": args.get("voucher_type"),
                "company": args.get("company"), "posting_date": ctx.now().date().to_string(),
                "inter_company_journal_entry_reference": args.get("name"),
            }))
        }),
    );
    let utils = |name: &str| format!("erpnext.accounts.utils.{name}");
    reg.whitelist(
        &utils("get_fiscal_year_filter_field"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            require(ctx, "Fiscal Year", Perm::Read, "")?;
            let options: Vec<Value> = fiscal_years(ctx, text(&args, "company"))?
                .into_iter()
                .map(|(name, start, end)| {
                    json!({"label": name, "value": name,
                        "query_value": [start.to_string(), end.to_string()]})
                })
                .collect();
            Ok(
                json!({"fieldtype": "Select", "options": options, "operator": "Between",
                "query_value": true}),
            )
        }),
    );
    reg.whitelist(
        &utils("get_account_balances"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| balances_of(ctx, &args)),
    );
    reg.whitelist(
        &utils("get_account_balances_coa"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| balances_of_chart(ctx, &args)),
    );
    let pr = |name: &str| format!("erpnext.accounts.doctype.payment_request.payment_request.{name}");
    reg.whitelist(
        &pr("get_default_message"),
        Method::new(|_: &mut Ctx<'_>, args: Row| {
            Ok(Value::from(default_message(text(&args, "payment_gateway"))))
        }),
    );
    reg.whitelist(
        &pr("get_subscription_details"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| subscription_details(ctx, &args)),
    );
    reg.whitelist(
        &pr("get_available_payment_schedules"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| available_schedules(ctx, &args)),
    );
    reg.whitelist(
        &pr("get_bank_account_query"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| bank_accounts(ctx, &args)),
    );
    reg.whitelist(
        &pr("get_payment_account"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| gateway_accounts(ctx, &args)),
    );
    reg.whitelist(
        &pr("get_open_payment_requests_query"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| open_requests(ctx, &args)),
    );
    reg.whitelist(
        "erpnext.accounts.doctype.subscription.subscription.get_plan_dimensions",
        Method::new(|ctx: &mut Ctx<'_>, args: Row| plan_dimensions(ctx, &args)),
    );
}
