//! POS Invoice (ACC-05-014) dan POS Invoice Merge Log (ACC-05-015): mode POS tanpa posting per transaksi.
//! POS Invoice memakai perhitungan dan validasi Sales Invoice; GL baru diposting lewat Sales Invoice gabungan
//! yang dibuat Merge Log saat sesi kasir ditutup.
//!
//! Belum: retur POS Invoice, penukaran loyalty, stok dan bundle, gabung per Customer Group. Poin loyalty
//! diperoleh pada Sales Invoice gabungan (di Python pada tiap POS Invoice).

use frappe_core::document::{self, Controller};
use frappe_core::meta::serde::Serialize;
use frappe_core::meta::serde::de::DeserializeOwned;
use frappe_core::meta::serde_json::{self, Map, Value, json};
use frappe_core::meta::{DocStatus, DocTypeInfo};
use frappe_core::method::Method;
use frappe_core::store::Row;
use frappe_core::{Ctx, Perm, Registry, Result, store};

use crate::common::{Money, doc_arg, flag, float, require, row_of, s, set, text, throw};
use crate::{PosInvoice, PosInvoiceMergeLog, SalesInvoice};

const INVOICE: &str = "POS Invoice";

/// Salin dokumen bertipe ke tipe lain dengan field yang sama (field tak dikenal ikut di `extra`).
fn convert<A: Serialize, B: DeserializeOwned>(doc: &A) -> Result<B> {
    let mut value = serde_json::to_value(doc)?;
    strip_nulls(&mut value);
    Ok(serde_json::from_value(value)?)
}

fn strip_nulls(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|_, v| !v.is_null());
            map.values_mut().for_each(strip_nulls);
        }
        Value::Array(rows) => rows.iter_mut().for_each(strip_nulls),
        _ => {}
    }
}

fn pos_invoice_mode(ctx: &mut Ctx<'_>) -> Result<bool> {
    if !ctx.registry.has("POS Settings") {
        return Ok(false);
    }
    let value = frappe_core::single::get_value(ctx, "POS Settings", "invoice_type")?;
    Ok(value.as_str() == Some(INVOICE))
}

/// `set_status` (tanpa status diskonto).
fn status_of(ctx: &Ctx<'_>, doc: &SalesInvoice, consolidated: bool) -> &'static str {
    match doc.base.docstatus {
        DocStatus::Draft => return "Draft",
        DocStatus::Cancelled => return "Cancelled",
        DocStatus::Submitted => {}
    }
    if consolidated {
        return "Consolidated";
    }
    let total = if doc.rounded_total.is_zero() {
        float(doc.grand_total)
    } else {
        float(doc.rounded_total)
    };
    let outstanding = float(doc.outstanding_amount);
    let overdue = doc.due_date.is_some_and(|d| d < ctx.now().date());
    if outstanding > 0.0 && overdue {
        "Overdue"
    } else if outstanding > 0.0 && outstanding < total {
        "Partly Paid"
    } else if outstanding > 0.0 {
        "Unpaid"
    } else {
        "Paid"
    }
}

impl Controller for PosInvoice {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut invoice: SalesInvoice = convert(self)?;
        if set(&invoice.customer).is_none() {
            return throw("Please select Customer first");
        }
        if !invoice.is_pos {
            return throw("POS Invoice should have the field Include Payment checked.");
        }
        if invoice.is_return {
            return throw("Return of a POS Invoice is not supported yet");
        }
        if invoice.redeem_loyalty_points {
            return throw("Loyalty redemption on a POS Invoice is not supported yet");
        }
        if !pos_invoice_mode(ctx)? {
            return throw("Sales Invoice mode is activated in POS. Please create Sales Invoice instead.");
        }
        // sesi kasir diperiksa di sini; Sales Invoice menolaknya pada mode POS Invoice
        invoice.is_created_using_pos = false;
        invoice.is_consolidated = false;
        let naming_series = invoice.naming_series.clone();
        Controller::validate(&mut invoice, ctx)?;
        invoice.naming_series = naming_series;
        if invoice.payments.is_empty() {
            return throw("At least one mode of payment is required for POS invoice.");
        }
        let Some(profile) = set(&invoice.pos_profile).map(str::to_string) else {
            return throw("POS Profile is mandatory to mark this invoice as POS Transaction.");
        };
        let row = row_of(ctx, "POS Profile", &profile)?;
        if text(&row, "company") != s(&invoice.company) {
            return throw(format!(
                "Company {} does not match with POS Profile Company {}",
                s(&invoice.company),
                text(&row, "company")
            ));
        }
        let manual = invoice
            .set_posting_time
            .then_some((invoice.posting_date, invoice.posting_time.map(|t| t.to_string())));
        crate::pos::check_opening_entry(ctx, &profile, manual)?;
        if self.base.docstatus == DocStatus::Submitted && !flag(&row, "allow_partial_payment") {
            let total = if invoice.rounded_total.is_zero() {
                invoice.grand_total
            } else {
                invoice.rounded_total
            };
            let paid = Money::of(ctx).flt(float(invoice.paid_amount) + float(invoice.write_off_amount));
            if paid < float(total) {
                return throw("Partial Payment in POS Transactions are not allowed.");
            }
        }
        let status = status_of(ctx, &invoice, false);
        let mut out: PosInvoice = convert(&invoice)?;
        out.base = self.base.clone();
        out.consolidated_invoice = None;
        out.status = Some(status.into());
        *self = out;
        Ok(())
    }

    fn before_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(consolidated) = set(&self.consolidated_invoice).map(str::to_string) else {
            return Ok(());
        };
        let invoice = row_of(ctx, "Sales Invoice", &consolidated)?;
        if invoice
            .get("docstatus")
            .map_or(0, |v| frappe_core::num::cint(v, 0))
            == 1
        {
            return throw(format!(
                "You need to cancel Sales Invoice {consolidated} to be able to cancel this document."
            ));
        }
        Ok(())
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.status = Some("Cancelled".into());
        let values = [("status", Value::from("Cancelled"))];
        store::set_value(ctx.store, INVOICE, &self.base.name, &values)
    }
}

/// Field milik satu baris yang tidak boleh ikut ke baris dokumen baru.
const ROW_IDENTITY: &[&str] = &[
    "name",
    "parent",
    "parenttype",
    "parentfield",
    "idx",
    "docstatus",
    "owner",
    "creation",
    "modified",
    "modified_by",
];

fn detach(row: &Value) -> Map<String, Value> {
    let mut row = row.as_object().cloned().unwrap_or_default();
    for key in ROW_IDENTITY {
        row.remove(*key);
    }
    row
}

fn rows<'v>(doc: &'v Value, table: &str) -> &'v [Value] {
    doc.get(table)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn amount(row: &Map<String, Value>, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)))
}

fn add(into: &mut Map<String, Value>, key: &str, value: f64) {
    let total = amount(into, key) + value;
    into.insert(key.into(), crate::common::json(total));
}

/// `merge_pos_invoice_into`: satu Sales Invoice dari beberapa POS Invoice.
fn merged(invoices: &[(String, Value)]) -> Map<String, Value> {
    let mut header = Map::new();
    let mut items = Vec::new();
    let mut taxes: Vec<Map<String, Value>> = Vec::new();
    let mut payments: Vec<Map<String, Value>> = Vec::new();
    let mut sums = Map::new();
    for (name, doc) in invoices {
        // header dokumen terakhir yang berlaku
        header = detach(doc);
        for key in [
            "rounding_adjustment",
            "base_rounding_adjustment",
            "rounded_total",
            "base_rounded_total",
            "change_amount",
            "base_change_amount",
            "change_adjustment",
            "base_change_adjustment",
            "write_off_amount",
            "base_write_off_amount",
        ] {
            add(&mut sums, key, doc.as_object().map_or(0.0, |d| amount(d, key)));
        }
        for item in rows(doc, "items") {
            let mut row = detach(item);
            for (to, from) in [
                ("rate", "net_rate"),
                ("amount", "net_amount"),
                ("base_amount", "base_net_amount"),
            ] {
                let value = row.get(from).cloned().unwrap_or(Value::from(0));
                row.insert(to.into(), value);
            }
            row.insert("price_list_rate".into(), Value::from(0));
            row.insert("pos_invoice".into(), Value::from(name.as_str()));
            row.insert(
                "pos_invoice_item".into(),
                item.get("name").cloned().unwrap_or(Value::Null),
            );
            items.push(Value::Object(row));
        }
        for tax in rows(doc, "taxes") {
            let mut row = detach(tax);
            let after = amount(&row, "tax_amount_after_discount_amount");
            let base_after = amount(&row, "base_tax_amount_after_discount_amount");
            let same = taxes.iter_mut().find(|t| {
                t.get("account_head") == row.get("account_head")
                    && t.get("cost_center") == row.get("cost_center")
            });
            if let Some(found) = same {
                add(found, "tax_amount", after);
                add(found, "base_tax_amount", base_after);
                continue;
            }
            row.remove("row_id");
            row.insert("charge_type".into(), Value::from("Actual"));
            row.insert("included_in_print_rate".into(), Value::from(0));
            row.insert("dont_recompute_tax".into(), Value::from(1));
            row.insert("tax_amount".into(), crate::common::json(after));
            row.insert("base_tax_amount".into(), crate::common::json(base_after));
            taxes.push(row);
        }
        for payment in rows(doc, "payments") {
            let row = detach(payment);
            let same = payments.iter_mut().find(|p| {
                p.get("account") == row.get("account")
                    && p.get("mode_of_payment") == row.get("mode_of_payment")
            });
            match same {
                Some(found) => {
                    add(found, "amount", amount(&row, "amount"));
                    add(found, "base_amount", amount(&row, "base_amount"));
                }
                None => payments.push(row),
            }
        }
    }
    header.append(&mut sums);
    header.insert("items".into(), Value::Array(items));
    header.insert(
        "taxes".into(),
        Value::Array(taxes.into_iter().map(Value::Object).collect()),
    );
    header.insert(
        "payments".into(),
        Value::Array(payments.into_iter().map(Value::Object).collect()),
    );
    for key in [
        "name",
        "status",
        "consolidated_invoice",
        "naming_series",
        "taxes_and_charges",
        "amended_from",
        "payment_schedule",
        "payment_terms_template",
        "sales_partner",
        "in_words",
        "base_in_words",
    ] {
        header.remove(key);
    }
    for (key, value) in [
        ("naming_series", json!("ACC-SINV-.YYYY.-")),
        ("is_pos", json!(1)),
        ("is_consolidated", json!(1)),
        ("is_created_using_pos", json!(0)),
        ("set_posting_time", json!(1)),
        ("write_off_outstanding_amount_automatically", json!(0)),
        ("additional_discount_percentage", json!(0)),
        ("discount_amount", json!(0)),
        ("ignore_pricing_rule", json!(1)),
        ("commission_rate", json!(0)),
        ("total_commission", json!(0)),
    ] {
        header.insert(key.into(), value);
    }
    header
}

impl PosInvoiceMergeLog {
    fn names(&self) -> Vec<String> {
        self.pos_invoices
            .iter()
            .map(|r| s(&r.pos_invoice).to_string())
            .collect()
    }
}

impl Controller for PosInvoiceMergeLog {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if s(&self.merge_invoices_based_on) == "Customer Group" {
            return throw("Merging by Customer Group is not supported yet");
        }
        let names = self.names();
        for (i, name) in names.iter().enumerate() {
            let idx = i + 1;
            if names[..i].contains(name) {
                return throw(format!("{name} is added multiple times"));
            }
            let invoice = row_of(ctx, INVOICE, name)?;
            if invoice
                .get("docstatus")
                .map_or(0, |v| frappe_core::num::cint(v, 0))
                != 1
            {
                return throw(format!("Row #{idx}: POS Invoice {name} is not submitted yet"));
            }
            if !text(&invoice, "consolidated_invoice").is_empty() {
                return throw(format!("Row #{idx}: POS Invoice {name} has been Consolidated"));
            }
            if text(&invoice, "customer") != s(&self.customer) {
                return throw(format!(
                    "Row #{idx}: POS Invoice {name} is not against customer {}",
                    s(&self.customer)
                ));
            }
        }
        Ok(())
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut invoices = Vec::new();
        for name in self.names() {
            let doc: PosInvoice = document::get(ctx, &name)?;
            invoices.push((name, serde_json::to_value(&doc)?));
        }
        if invoices.is_empty() {
            return Ok(());
        }
        let mut values = merged(&invoices);
        values.insert("customer".into(), Value::from(s(&self.customer)));
        for (key, value) in [
            ("posting_date", self.posting_date.map(|d| d.to_string())),
            ("posting_time", self.posting_time.map(|t| t.to_string())),
        ] {
            if let Some(value) = value {
                values.insert(key.into(), Value::from(value));
            }
        }
        let mut value = Value::Object(values);
        strip_nulls(&mut value);
        let mut consolidated: SalesInvoice = serde_json::from_value(value)?;
        document::insert(ctx, &mut consolidated)?;
        document::submit(ctx, &mut consolidated)?;
        let name = consolidated.base.name.clone();
        self.consolidated_invoice = Some(name.clone());
        let values = [("consolidated_invoice", Value::from(name.as_str()))];
        store::set_value(ctx.store, Self::DOCTYPE, &self.base.name, &values)?;
        for (invoice, _) in &invoices {
            let values = [
                ("consolidated_invoice", Value::from(name.as_str())),
                ("status", Value::from("Consolidated")),
            ];
            store::set_value(ctx.store, INVOICE, invoice, &values)?;
        }
        Ok(())
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        // lepas dulu dari POS Invoice agar Sales Invoice gabungan boleh dibatalkan
        for name in self.names() {
            let doc: PosInvoice = document::get(ctx, &name)?;
            let invoice: SalesInvoice = convert(&doc)?;
            let status = status_of(ctx, &invoice, false);
            let values = [
                ("consolidated_invoice", Value::Null),
                ("status", Value::from(status)),
            ];
            store::set_value(ctx.store, INVOICE, &name, &values)?;
        }
        if let Some(name) = set(&self.consolidated_invoice).map(str::to_string) {
            let mut consolidated: SalesInvoice = document::get(ctx, &name)?;
            if consolidated.base.docstatus == DocStatus::Submitted {
                document::cancel(ctx, &mut consolidated)?;
            }
        }
        Ok(())
    }
}

/// `update_payments`: tambah pembayaran pada POS Invoice tersubmit yang belum lunas dan belum digabung.
fn update_payments(ctx: &mut Ctx<'_>, name: &str, payments: &[Value]) -> Result<()> {
    let doc: PosInvoice = document::get(ctx, name)?;
    let invoice: SalesInvoice = convert(&doc)?;
    if set(&doc.consolidated_invoice).is_some() {
        return throw("Create Payment Entry for Consolidated POS Invoices.");
    }
    if invoice.base.docstatus != DocStatus::Submitted {
        return throw("Payments can only be added to a submitted POS Invoice");
    }
    let profile = s(&invoice.pos_profile).to_string();
    let allowed = crate::payment_mapper::child_rows(ctx, "POS Payment Method", &profile, "payments")?;
    let money = Money::of(ctx);
    let gross = if invoice.rounded_total.is_zero() {
        invoice.grand_total
    } else {
        invoice.rounded_total
    };
    let total = money.flt(float(gross) - float(invoice.write_off_amount));
    let mut paid = money.flt(float(invoice.paid_amount));
    if paid >= total {
        return throw("This invoice has already been paid.");
    }
    let rate = float(invoice.conversion_rate);
    let company = s(&invoice.company).to_string();
    let mut idx = invoice.payments.len();
    for payment in payments {
        let mode = payment
            .get("mode_of_payment")
            .and_then(Value::as_str)
            .unwrap_or("");
        let value = payment
            .get("amount")
            .map_or(0.0, |v| float(frappe_core::num::flt(v)));
        if value <= 0.0 {
            return throw("Payment amount must be greater than 0.");
        }
        if !allowed.iter().any(|r| text(r, "mode_of_payment") == mode) {
            return throw(format!(
                "Mode of Payment {mode} is not allowed in POS Profile {profile}."
            ));
        }
        let filters = [
            ("parent", Value::from(mode)),
            ("company", Value::from(company.as_str())),
        ];
        let account = ctx
            .store
            .find("Mode of Payment Account", &filters)?
            .first()
            .map(|r| text(r, "default_account").to_string())
            .unwrap_or_default();
        if account.is_empty() {
            return throw(format!("Please set a default account for Mode of Payment {mode}"));
        }
        let kind = text(&row_of(ctx, "Mode of Payment", mode)?, "type").to_string();
        idx += 1;
        let row = json!({"name": format!("{name}-pay-{idx}"), "parent": name, "parenttype": INVOICE,
            "parentfield": "payments", "idx": idx, "docstatus": 1, "mode_of_payment": mode,
            "account": account, "type": kind, "amount": crate::common::json(value),
            "base_amount": crate::common::json(money.flt(value * rate))});
        ctx.store
            .insert("Sales Invoice Payment", serde_json::from_value(row)?)?;
        paid = money.flt(paid + value);
    }
    let change = money.flt((paid - total).max(0.0));
    let values = [
        ("paid_amount", crate::common::json(paid)),
        ("base_paid_amount", crate::common::json(money.flt(paid * rate))),
        (
            "outstanding_amount",
            crate::common::json(money.flt((total - paid).max(0.0))),
        ),
        ("change_amount", crate::common::json(change)),
        (
            "base_change_amount",
            crate::common::json(money.flt(change * rate)),
        ),
    ];
    store::set_value(ctx.store, INVOICE, name, &values)?;
    let doc: PosInvoice = document::get(ctx, name)?;
    let invoice: SalesInvoice = convert(&doc)?;
    let status = status_of(ctx, &invoice, false);
    store::set_value(ctx.store, INVOICE, name, &[("status", Value::from(status))])
}

/// `set_missing_values` POS Invoice untuk form: isi dari POS Profile, pihak, dan item.
fn filled(ctx: &mut Ctx<'_>, doc: Row) -> Result<Value> {
    let doc: PosInvoice = serde_json::from_value(Value::Object(doc))?;
    let mut invoice: SalesInvoice = convert(&doc)?;
    invoice.fill_missing(ctx)?;
    let out: PosInvoice = convert(&invoice)?;
    Ok(serde_json::to_value(out)?)
}

/// `make_merge_log`: draft Merge Log dari POS Invoice yang dipilih.
fn make_merge_log(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let invoices = match args.get("invoices") {
        Some(Value::String(text)) => serde_json::from_str::<Vec<Value>>(text)?,
        Some(Value::Array(rows)) => rows.clone(),
        _ => Vec::new(),
    };
    if invoices.is_empty() {
        return throw("At least one invoice has to be selected.");
    }
    let mut lines = Vec::new();
    let mut customer = String::new();
    for entry in &invoices {
        let name = entry.get("name").and_then(Value::as_str).unwrap_or("");
        require(ctx, INVOICE, Perm::Read, name)?;
        let row = row_of(ctx, INVOICE, name)?;
        customer = text(&row, "customer").to_string();
        lines.push(json!({"pos_invoice": name, "customer": row.get("customer"),
            "posting_date": row.get("posting_date"), "grand_total": row.get("grand_total")}));
    }
    let log: PosInvoiceMergeLog = serde_json::from_value(json!({
        "posting_date": ctx.now().date().to_string(), "merge_invoices_based_on": "Customer",
        "customer": customer, "pos_invoices": lines,
    }))?;
    Ok(serde_json::to_value(log)?)
}

pub fn register(reg: &mut Registry) {
    const PATH: &str = "erpnext.accounts.doctype.pos_invoice.pos_invoice";
    reg.whitelist(
        &format!("{PATH}.update_payments"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let doc = doc_arg(&args)?;
            let name = text(&doc, "name").to_string();
            require(ctx, INVOICE, Perm::Write, &name)?;
            let payments = match args.get("payments") {
                Some(Value::String(text)) => serde_json::from_str::<Vec<Value>>(text)?,
                Some(Value::Array(rows)) => rows.clone(),
                _ => Vec::new(),
            };
            update_payments(ctx, &name, &payments)?;
            Ok(Value::Null)
        })
        .methods(&["POST"]),
    );
    reg.whitelist(
        &format!("{PATH}.set_missing_values"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            require(ctx, INVOICE, Perm::Create, "")?;
            filled(ctx, doc_arg(&args)?)
        })
        .methods(&["POST"]),
    );
    reg.whitelist(
        &format!("{PATH}.make_merge_log"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| make_merge_log(ctx, &args)).methods(&["POST"]),
    );
    reg.whitelist(
        "erpnext.accounts.doctype.sales_invoice.sales_invoice.set_missing_values",
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            require(ctx, "Sales Invoice", Perm::Create, "")?;
            let mut invoice: SalesInvoice = serde_json::from_value(Value::Object(doc_arg(&args)?))?;
            invoice.fill_missing(ctx)?;
            Ok(serde_json::to_value(invoice)?)
        })
        .methods(&["POST"]),
    );
}
