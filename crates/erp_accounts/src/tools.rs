//! Alat bantu Single: Bisect Accounting Statements (ACC-03-004), Currency Exchange Settings (ACC-03-006) dan
//! POS Settings (ACC-03-009).
//!
//! Beda dari Python: penyedia kurs tidak dipanggil saat pengaturan disimpan (belum ada klien HTTP).

use std::collections::VecDeque;

use frappe_core::document::Controller;
use frappe_core::meta::chrono::{Days, NaiveDateTime};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::meta::{DocTypeInfo, FieldType};
use frappe_core::method::Method;
use frappe_core::permissions::Perm;
use frappe_core::store::Row;
use frappe_core::{Ctx, Registry, Result, single};

use crate::common::{flag, require, s, set, text, throw};
use crate::reports::financial_statements::primitive_summaries;
use crate::{
    BisectAccountingStatements, CurrencyExchangeSettings, CurrencyExchangeSettingsDetails,
    CurrencyExchangeSettingsResult, PosSettings,
};

const DATETIME: &str = "%Y-%m-%d %H:%M:%S";

// -------------------------------------------------------------------------------------------------
// Bisect

struct Node {
    from: NaiveDateTime,
    to: NaiveDateTime,
    root: Option<usize>,
    left: Option<usize>,
    right: Option<usize>,
}

fn parse(value: &str) -> Result<NaiveDateTime> {
    let value = value.split('.').next().unwrap_or(value);
    NaiveDateTime::parse_from_str(value, DATETIME)
        .or_else(|_| NaiveDateTime::parse_from_str(&format!("{value} 00:00:00"), DATETIME))
        .or_else(|_| throw(format!("Invalid date: {value}")))
}

/// Pohon biner rentang tanggal, urutan pembuatan node menurut BFS atau DFS (penentu nomor node).
fn tree(from: NaiveDateTime, to: NaiveDateTime, depth_first: bool) -> Result<Vec<Node>> {
    let node = |from, to, root| Node {
        from,
        to,
        root,
        left: None,
        right: None,
    };
    let mut nodes = vec![node(from, to, None)];
    let mut queue = VecDeque::from([0]);
    while let Some(current) = if depth_first {
        queue.pop_back()
    } else {
        queue.pop_front()
    } {
        let (from, to) = (nodes[current].from, nodes[current].to);
        let days = (to - from).num_days();
        if days <= 0 {
            continue;
        }
        if nodes.len() > 20_000 {
            return throw("Date range is too long to bisect");
        }
        let half = u64::try_from(days / 2).unwrap_or(0);
        let (Some(middle), Some(next)) = (
            from.checked_add_days(Days::new(half)),
            from.checked_add_days(Days::new(half + 1)),
        ) else {
            return throw("Date out of range");
        };
        let left = nodes.len();
        nodes.push(node(from, middle, Some(current)));
        nodes.push(node(next, to, Some(current)));
        nodes[current].left = Some(left);
        nodes[current].right = Some(left + 1);
        queue.push_back(left);
        queue.push_back(left + 1);
    }
    Ok(nodes)
}

fn value(ctx: &mut Ctx<'_>, field: &str) -> Result<String> {
    let value = single::get_value(ctx, BisectAccountingStatements::DOCTYPE, field)?;
    Ok(value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_string)
        .trim_matches('"')
        .to_string())
}

/// Ringkasan P&L dan neraca untuk rentang saat ini.
fn summary(ctx: &mut Ctx<'_>, from: &str, to: &str) -> Result<(f64, f64)> {
    let company = value(ctx, "company")?;
    let Value::Object(filters) = json!({"company": company, "filter_based_on": "Date Range",
        "period_start_date": from.get(..10), "period_end_date": to.get(..10), "periodicity": "Yearly"})
    else {
        return Ok((0.0, 0.0));
    };
    primitive_summaries(ctx, &filters.into_iter().collect())
}

fn number(value: f64) -> Value {
    Value::from(value)
}

fn state(ctx: &mut Ctx<'_>) -> Result<Value> {
    let mut out = serde_json::Map::new();
    for field in [
        "current_node",
        "current_from_date",
        "current_to_date",
        "p_l_summary",
        "b_s_summary",
        "difference",
    ] {
        let mut value = single::get_value(ctx, BisectAccountingStatements::DOCTYPE, field)?;
        // Float Single dibaca sebagai teks desimal
        if matches!(field, "p_l_summary" | "b_s_summary" | "difference") {
            value = number(crate::common::float(frappe_core::num::flt(&value)));
        }
        out.insert(field.into(), value);
    }
    Ok(Value::Object(out))
}

/// `build_tree`.
pub fn build_tree(ctx: &mut Ctx<'_>) -> Result<Value> {
    let (from_text, to_text) = (value(ctx, "from_date")?, value(ctx, "to_date")?);
    let (from, to) = (parse(&from_text)?, parse(&to_text)?);
    if from > to {
        return throw(format!(
            "From Date: {from_text} cannot be greater than To date: {to_text}"
        ));
    }
    let nodes = tree(from, to, value(ctx, "algorithm")? == "DFS")?;
    ctx.transaction(|ctx| {
        ctx.store.delete("Bisect Nodes", &[])?;
        let name = |i: Option<usize>| i.map(|i| (i + 1).to_string());
        let now = ctx.now().format(DATETIME).to_string();
        for (i, node) in nodes.iter().enumerate() {
            let row = json!({"name": (i + 1).to_string(), "root": name(node.root),
                "left_child": name(node.left), "right_child": name(node.right),
                "period_from_date": node.from.format(DATETIME).to_string(),
                "period_to_date": node.to.format(DATETIME).to_string(),
                "generated": 0, "docstatus": 0, "owner": ctx.user, "modified_by": ctx.user,
                "creation": now, "modified": now});
            if let Value::Object(row) = row {
                ctx.store.insert("Bisect Nodes", row.into_iter().collect())?;
            }
        }
        let (profit, sheet) = summary(ctx, &from_text, &to_text)?;
        single::set_value(
            ctx,
            BisectAccountingStatements::DOCTYPE,
            &[
                ("current_node", Value::from("1")),
                ("current_from_date", Value::from(from_text.as_str())),
                ("current_to_date", Value::from(to_text.as_str())),
                ("p_l_summary", number(profit)),
                ("b_s_summary", number(sheet)),
                ("difference", number((profit - sheet).abs())),
            ],
        )?;
        state(ctx)
    })
}

/// `bisect_left`, `bisect_right`, `move_up`: pindah ke node lain, ambil atau hitung ringkasannya.
pub fn step(ctx: &mut Ctx<'_>, field: &str) -> Result<Value> {
    let current = value(ctx, "current_node")?;
    if current.is_empty() {
        return state(ctx);
    }
    let nodes = |ctx: &mut Ctx<'_>, name: &str| -> Result<Row> {
        Ok(ctx
            .store
            .find("Bisect Nodes", &[("name", Value::from(name))])?
            .into_iter()
            .next()
            .unwrap_or_default())
    };
    let next = text(&nodes(ctx, &current)?, field).to_string();
    if next.is_empty() {
        let message = match field {
            "left_child" => "No more children on Left",
            "right_child" => "No more children on Right",
            _ => "Reached Root",
        };
        return Ok(json!({"message": message}));
    }
    ctx.transaction(|ctx| {
        let node = nodes(ctx, &next)?;
        let (from, to) = (
            text(&node, "period_from_date").to_string(),
            text(&node, "period_to_date").to_string(),
        );
        let (profit, sheet) = if flag(&node, "generated") {
            let read = |key| {
                node.get(key)
                    .map_or(0.0, |v| crate::common::float(frappe_core::num::flt(v)))
            };
            (read("profit_loss_summary"), read("balance_sheet_summary"))
        } else {
            let (profit, sheet) = summary(ctx, &from, &to)?;
            // nama node bigint (autoincrement) dan `PgStore::update` membandingkannya sebagai teks, jadi baris
            // ditulis ulang
            let mut update = node.clone();
            update.insert("profit_loss_summary".into(), number(profit));
            update.insert("balance_sheet_summary".into(), number(sheet));
            update.insert("difference".into(), number((profit - sheet).abs()));
            update.insert("generated".into(), Value::from(1));
            ctx.store
                .delete("Bisect Nodes", &[("name", Value::from(next.as_str()))])?;
            ctx.store.insert("Bisect Nodes", update)?;
            (profit, sheet)
        };
        single::set_value(
            ctx,
            BisectAccountingStatements::DOCTYPE,
            &[
                ("current_node", Value::from(next.as_str())),
                ("current_from_date", Value::from(from.as_str())),
                ("current_to_date", Value::from(to.as_str())),
                ("p_l_summary", number(profit)),
                ("b_s_summary", number(sheet)),
                ("difference", number((profit - sheet).abs())),
            ],
        )?;
        state(ctx)
    })
}

impl Controller for BisectAccountingStatements {
    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        if let (Some(from), Some(to)) = (self.from_date, self.to_date) {
            if from > to {
                return throw(format!("From Date: {from} cannot be greater than To date: {to}"));
            }
        }
        Ok(())
    }
}

// -------------------------------------------------------------------------------------------------
// Currency Exchange Settings

/// `get_api_endpoint`.
pub fn api_endpoint(provider: &str, use_http: bool) -> Option<String> {
    let path = match provider {
        "exchangerate.host" => "api.exchangerate.host/convert",
        "frankfurter.app" => "api.frankfurter.app/{transaction_date}",
        "frankfurter.dev" => "api.frankfurter.dev/v1/{transaction_date}",
        "frankfurter.dev - v2" => "api.frankfurter.dev/v2/rate/{from_currency}/{to_currency}",
        _ => return None,
    };
    let protocol = if use_http { "http://" } else { "https://" };
    Some(format!("{protocol}{path}"))
}

impl Controller for CurrencyExchangeSettings {
    /// `set_parameters_and_result`.
    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        let provider = s(&self.service_provider).to_string();
        let (keys, params): (&[&str], &[(&str, &str)]) = match provider.as_str() {
            "exchangerate.host" => {
                if set(&self.access_key).is_none() {
                    return throw(format!("Access Key is required for Service Provider: {provider}"));
                }
                (
                    &["result"],
                    &[
                        ("amount", "1"),
                        ("date", "{transaction_date}"),
                        ("from", "{from_currency}"),
                        ("to", "{to_currency}"),
                    ],
                )
            }
            "frankfurter.dev" | "frankfurter.app" => (
                &["rates", "{to_currency}"],
                &[("base", "{from_currency}"), ("symbols", "{to_currency}")],
            ),
            "frankfurter.dev - v2" => (&["rate"], &[("date", "{transaction_date}")]),
            _ => return Ok(()),
        };
        self.api_endpoint = api_endpoint(&provider, self.use_http);
        self.result_key = keys
            .iter()
            .map(|key| CurrencyExchangeSettingsResult {
                key: Some((*key).to_string()),
                ..CurrencyExchangeSettingsResult::default()
            })
            .collect();
        self.req_params = params
            .iter()
            .map(|(key, value)| CurrencyExchangeSettingsDetails {
                key: Some((*key).to_string()),
                value: Some((*value).to_string()),
                ..CurrencyExchangeSettingsDetails::default()
            })
            .collect();
        Ok(())
    }
}

// -------------------------------------------------------------------------------------------------
// POS Settings

const SEARCH_FIELD_TYPES: &[&str] = &[
    "Data",
    "Link",
    "Dynamic Link",
    "Long Text",
    "Select",
    "Small Text",
    "Text",
    "Text Editor",
];

const EXCLUDED_SEARCH_FIELDS: &[&str] = &[
    "naming_series",
    "item_code",
    "item_name",
    "stock_uom",
    "asset_naming_series",
    "default_material_request_type",
    "valuation_method",
    "warranty_period",
    "weight_uom",
    "batch_number_series",
    "serial_no_series",
    "purchase_uom",
    "customs_tariff_number",
    "sales_uom",
    "deferred_revenue_account",
    "deferred_expense_account",
    "quality_inspection_template",
    "route",
    "slideshow",
    "website_image_alt",
    "thumbnail",
    "web_long_description",
];

/// Field Item yang dapat dicari di POS: (fieldname, "Label (fieldname)").
fn searchable_item_fields(ctx: &mut Ctx<'_>) -> Result<Vec<(String, String)>> {
    Ok(ctx
        .doctype("Item")?
        .fields
        .iter()
        .filter(|f| {
            SEARCH_FIELD_TYPES.contains(&f.fieldtype.as_str())
                && !EXCLUDED_SEARCH_FIELDS.contains(&f.fieldname.as_str())
        })
        .map(|f| {
            let label = f.label.clone().unwrap_or_default();
            (f.fieldname.clone(), format!("{label} ({})", f.fieldname))
        })
        .collect())
}

fn duplicate<'a>(mut names: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let mut seen = Vec::new();
    names.find(|name| {
        let found = seen.contains(name);
        seen.push(*name);
        found
    })
}

impl Controller for PosSettings {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let old = single::get_value(ctx, Self::DOCTYPE, "invoice_type")?;
        let kind = s(&self.invoice_type).to_string();
        if old.as_str().unwrap_or("") != kind {
            let filters = [("docstatus", Value::from(1)), ("status", Value::from("Open"))];
            if ctx.registry.has("POS Opening Entry")
                && !ctx.store.find("POS Opening Entry", &filters)?.is_empty()
            {
                return throw("Invoice Type cannot be changed with opened Opening Entries.");
            }
            if kind == "Sales Invoice" && ctx.registry.has("POS Invoice") {
                let pending: Vec<String> = ctx
                    .store
                    .find("POS Invoice", &[("docstatus", Value::from(1))])?
                    .iter()
                    .filter(|r| text(r, "consolidated_invoice").is_empty())
                    .take(10)
                    .map(|r| text(r, "name").to_string())
                    .collect();
                if !pending.is_empty() {
                    return throw(format!(
                        "Invoice Type cannot be changed to Sales Invoice while POS Invoices {} are not consolidated. Consolidate them with a POS Closing Entry or a POS Invoice Merge Log first.",
                        pending.join(", ")
                    ));
                }
            }
        }
        if let Some(field) = duplicate(self.invoice_fields.iter().map(|f| s(&f.fieldname))) {
            return throw(format!("'{field}' has been already added."));
        }
        if !kind.is_empty() {
            let meta = ctx.doctype(&kind)?;
            for (i, row) in self.invoice_fields.iter_mut().enumerate() {
                let name = s(&row.fieldname).to_string();
                let df = meta
                    .fields
                    .iter()
                    .find(|f| f.fieldname == name)
                    .filter(|f| !f.fieldtype.is_no_value() || f.fieldtype == FieldType::Button);
                let Some(df) = df else {
                    return throw(format!(
                        "Row #{}: '{name}' is not a valid field of {kind}.",
                        i + 1
                    ));
                };
                row.label.clone_from(&df.label);
                row.fieldtype = Some(df.fieldtype.as_str().to_string());
                row.options.clone_from(&df.options);
            }
        }
        if let Some(field) = duplicate(self.pos_search_fields.iter().map(|f| s(&f.fieldname))) {
            return throw(format!("'{field}' has been already added."));
        }
        if !self.pos_search_fields.is_empty() {
            let searchable = searchable_item_fields(ctx)?;
            for (i, row) in self.pos_search_fields.iter().enumerate() {
                let (name, label) = (s(&row.fieldname), s(&row.field));
                let Some((_, option)) = searchable.iter().find(|(f, _)| f == name) else {
                    return throw(format!(
                        "Row #{}: '{name}' cannot be used to search items.",
                        i + 1
                    ));
                };
                if option != label {
                    return throw(format!("Row #{}: '{label}' does not match {name}.", i + 1));
                }
            }
        }
        Ok(())
    }
}

pub fn register(reg: &mut Registry) {
    const BISECT: &str = "erpnext.accounts.doctype.bisect_accounting_statements.bisect_accounting_statements";
    reg.whitelist(
        &format!("{BISECT}.build_tree"),
        Method::new(|ctx: &mut Ctx<'_>, _: Row| {
            require(ctx, BisectAccountingStatements::DOCTYPE, Perm::Write, "")?;
            build_tree(ctx)
        })
        .methods(&["POST"]),
    );
    for (name, field) in [
        ("bisect_left", "left_child"),
        ("bisect_right", "right_child"),
        ("move_up", "root"),
    ] {
        reg.whitelist(
            &format!("{BISECT}.{name}"),
            Method::new(move |ctx: &mut Ctx<'_>, _: Row| {
                require(ctx, BisectAccountingStatements::DOCTYPE, Perm::Write, "")?;
                step(ctx, field)
            })
            .methods(&["POST"]),
        );
    }
    reg.whitelist(
        "erpnext.accounts.doctype.pos_settings.pos_settings.get_pos_search_field_options",
        Method::new(|ctx: &mut Ctx<'_>, _: Row| {
            require(ctx, PosSettings::DOCTYPE, Perm::Read, "")?;
            Ok(Value::Array(
                searchable_item_fields(ctx)?
                    .into_iter()
                    .map(|(fieldname, option)| json!({"option": option, "fieldname": fieldname}))
                    .collect(),
            ))
        }),
    );
    reg.whitelist(
        "erpnext.accounts.doctype.currency_exchange_settings.currency_exchange_settings.get_api_endpoint",
        Method::new(|_: &mut Ctx<'_>, args: Row| {
            let endpoint = api_endpoint(text(&args, "service_provider"), flag(&args, "use_http"));
            Ok(endpoint.map_or(Value::Null, Value::from))
        }),
    );
}
