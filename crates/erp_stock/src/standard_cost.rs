//! Item Standard Cost (STK-05-003): rate standar item per company. Submit merevaluasi stok di tangan lewat
//! Stock Reconciliation; Stock Ledger item ber-metode Standard Cost selalu memakai rate ini
//! (`erp_stock_core::ledger::standard_rate`), dan selisihnya terhadap nilai dokumen dibukukan sebagai varians.

use erp_stock_core::balance::ValuationMethod;
use erp_stock_core::ledger::valuation_method;
use frappe_core::document::{self, Controller};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::method::Method;
use frappe_core::num::cint;
use frappe_core::permissions::{self, Perm};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Registry, Result};

use crate::common::{decimal, flag, float, item_default, row_of, s, set, text, throw};
use crate::company_restriction::{allowed_companies, blocked_masters};
use crate::{ItemStandardCost, StockReconciliation, StockReconciliationItem};

const DOCTYPE: &str = "Item Standard Cost";

fn number(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)))
}

/// Record submitted lain untuk item dan company yang sama, urut tanggal berlaku.
fn submitted(ctx: &mut Ctx<'_>, item_code: &str, company: &str, exclude: &str) -> Result<Vec<Row>> {
    let filters = [
        ("item_code", Value::from(item_code)),
        ("company", Value::from(company)),
        ("docstatus", Value::from(1)),
    ];
    let mut rows = ctx.store.find(DOCTYPE, &filters)?;
    rows.retain(|r| text(r, "name") != exclude);
    rows.sort_by_key(|r| {
        (
            text(r, "effective_date").to_string(),
            text(r, "creation").to_string(),
        )
    });
    Ok(rows)
}

/// SLE aktif item di company.
fn ledger(ctx: &mut Ctx<'_>, item_code: &str, company: &str) -> Result<Vec<Row>> {
    let filters = [
        ("item_code", Value::from(item_code)),
        ("company", Value::from(company)),
        ("is_cancelled", Value::from(0)),
    ];
    ctx.store.find("Stock Ledger Entry", &filters)
}

/// `get_warehouse_wise_balance`: qty di tangan per gudang milik company (yang tidak nol).
pub(crate) fn balances(ctx: &mut Ctx<'_>, item_code: &str, company: &str) -> Result<Vec<(String, f64)>> {
    let mut out = Vec::new();
    for bin in ctx.store.find("Bin", &[("item_code", Value::from(item_code))])? {
        let warehouse = text(&bin, "warehouse").to_string();
        let quantity = number(&bin, "actual_qty");
        if quantity != 0.0 && text(&row_of(ctx, "Warehouse", &warehouse)?, "company") == company {
            out.push((warehouse, quantity));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// `has_stock_activity_on_or_after_effective_date`, selain voucher revaluasi record ini.
pub(crate) fn has_activity_since(
    ctx: &mut Ctx<'_>,
    item_code: &str,
    company: &str,
    effective_date: &str,
    revaluation: &str,
) -> Result<bool> {
    let boundary = format!("{effective_date} 00:00:00.000000");
    Ok(ledger(ctx, item_code, company)?
        .iter()
        .any(|r| text(r, "posting_datetime") >= boundary.as_str() && text(r, "voucher_no") != revaluation))
}

impl ItemStandardCost {
    fn check_rate(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let (item_code, company) = (s(&self.item_code).to_string(), s(&self.company).to_string());
        if !flag(&row_of(ctx, "Item", &item_code)?, "is_stock_item") {
            return throw(format!("{item_code} is not a stock item."));
        }
        if valuation_method(ctx, &item_code, &company)? != ValuationMethod::StandardCost {
            return throw(format!(
                "Valuation Method of Item {item_code} must be set to 'Standard Cost'."
            ));
        }
        let today = ctx.now().date();
        let Some(effective) = self.effective_date else {
            return throw("Effective Date is required");
        };
        if effective > today {
            return throw("Effective Date cannot be a future date.");
        }
        let last = submitted(ctx, &item_code, &company, &self.base.name)?.pop();
        if let Some(last) = &last {
            if effective.to_string().as_str() <= text(last, "effective_date") {
                return throw(format!(
                    "Effective Date must be after {} (the last Standard Cost {}).",
                    text(last, "effective_date"),
                    text(last, "name")
                ));
            }
        }
        if self.standard_rate <= Decimal::ZERO {
            return throw("Standard Valuation Rate must be greater than zero.");
        }
        let entries = ledger(ctx, &item_code, &company)?;
        if last.is_none() {
            if !entries.is_empty() {
                return throw(format!(
                    "Standard Cost can only be set up for {item_code} in {company} before any stock \
                     transaction exists."
                ));
            }
            return Ok(());
        }
        let latest = entries.iter().map(|r| text(r, "posting_date")).max();
        match latest {
            Some(date) if effective.to_string().as_str() < date => throw(format!(
                "Effective Date cannot be before the last stock transaction date {date}."
            )),
            _ => Ok(()),
        }
    }

    /// `validate_no_negative_stock`: saldo setelah revaluasi tidak boleh negatif.
    fn check_negative_stock(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let item_code = s(&self.item_code).to_string();
        let mut resulting = Vec::new();
        if let Some(entry) = set(&self.revaluation_entry) {
            let filters = [
                ("parent", Value::from(entry)),
                ("item_code", Value::from(item_code.as_str())),
            ];
            for row in ctx.store.find("Stock Reconciliation Item", &filters)? {
                resulting.push((text(&row, "warehouse").to_string(), number(&row, "qty")));
            }
        }
        let negative: Vec<String> = balances(ctx, &item_code, s(&self.company))?
            .into_iter()
            .filter(|(warehouse, quantity)| {
                resulting
                    .iter()
                    .find(|(w, _)| w == warehouse)
                    .map_or(*quantity, |(_, q)| *q)
                    < 0.0
            })
            .map(|(warehouse, _)| warehouse)
            .collect();
        if negative.is_empty() {
            return Ok(());
        }
        throw(format!(
            "Item {item_code} has negative stock in {}. Bring the stock to zero or above before setting a new \
             Standard Valuation Rate.",
            negative.join(", ")
        ))
    }

    /// `create_revaluation_entry`: Stock Reconciliation yang menilai ulang stok di tangan ke rate baru.
    fn revalue(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let (item_code, company) = (s(&self.item_code).to_string(), s(&self.company).to_string());
        let balances = balances(ctx, &item_code, &company)?;
        if balances.is_empty() {
            return Ok(());
        }
        // setelah gerakan stok terakhir pada tanggal berlaku, agar qty saat ini tidak dimundurkan
        let effective = self.effective_date;
        let day = effective.map(|d| d.to_string()).unwrap_or_default();
        let last = ledger(ctx, &item_code, &company)?
            .iter()
            .filter(|r| text(r, "posting_date") == day)
            .map(|r| text(r, "posting_datetime").to_string())
            .max();
        let time = last
            .and_then(|at| at.get(11..).map(str::to_string))
            .map(Value::from)
            .map_or_else(|| Ok(ctx.now().time()), serde_json::from_value)?;
        let mut reconciliation = StockReconciliation {
            company: Some(company),
            naming_series: Some("MAT-RECO-.YYYY.-".into()),
            purpose: Some("Stock Reconciliation".into()),
            posting_date: effective,
            posting_time: Some(time),
            set_posting_time: true,
            items: balances
                .into_iter()
                .map(|(warehouse, quantity)| StockReconciliationItem {
                    item_code: Some(item_code.clone()),
                    warehouse: Some(warehouse),
                    qty: decimal(quantity),
                    valuation_rate: self.standard_rate,
                    ..StockReconciliationItem::default()
                })
                .collect(),
            ..StockReconciliation::default()
        };
        ctx.with_flags(
            |f| f.ignore_permissions = true,
            |ctx| {
                document::insert(ctx, &mut reconciliation)?;
                document::submit(ctx, &mut reconciliation)
            },
        )?;
        let name = reconciliation.base.name;
        store::set_value(
            ctx.store,
            DOCTYPE,
            &self.base.name,
            &[("revaluation_entry", Value::from(name.as_str()))],
        )?;
        self.revaluation_entry = Some(name);
        Ok(())
    }
}

impl Controller for ItemStandardCost {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.check_rate(ctx)
    }

    fn before_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.check_negative_stock(ctx)
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        // Stock Reconciliation yang mencatat rate ini sudah merevaluasi sendiri
        if set(&self.revaluation_entry).is_some() {
            return Ok(());
        }
        self.revalue(ctx)
    }

    fn before_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let revaluation = s(&self.revaluation_entry).to_string();
        if !revaluation.is_empty() {
            let source = row_of(ctx, "Stock Reconciliation", &revaluation)?;
            let creation = row_of(ctx, DOCTYPE, &self.base.name)?;
            if cint(source.get("docstatus").unwrap_or(&Value::Null), 0) == 1
                && text(&source, "creation") < text(&creation, "creation")
            {
                return throw(format!(
                    "Item Standard Cost {} was created by Stock Reconciliation {revaluation}. Cancel the Stock \
                     Reconciliation instead.",
                    self.base.name
                ));
            }
        }
        let item_code = s(&self.item_code).to_string();
        let date = self.effective_date.map(|d| d.to_string()).unwrap_or_default();
        if has_activity_since(ctx, &item_code, s(&self.company), &date, &revaluation)? {
            return throw(format!(
                "Item Standard Cost cannot be cancelled because stock transactions exist for Item {item_code} \
                 on or after the Effective Date {date}. Cancel those transactions first."
            ));
        }
        Ok(())
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(revaluation) = set(&self.revaluation_entry).map(str::to_string) else {
            return Ok(());
        };
        let source = row_of(ctx, "Stock Reconciliation", &revaluation)?;
        if cint(source.get("docstatus").unwrap_or(&Value::Null), 0) != 1 {
            return Ok(());
        }
        let mut reconciliation: StockReconciliation = document::get(ctx, &revaluation)?;
        ctx.with_flags(
            |f| f.ignore_permissions = true,
            |ctx| document::cancel(ctx, &mut reconciliation),
        )
    }
}

/// Jenis varians Standard Cost beserta akunnya di Item Default dan Company.
pub(crate) struct Variance {
    pub(crate) label: &'static str,
    item_field: &'static str,
    company_field: &'static str,
}

/// Selisih harga beli (`get_purchase_price_variance_account`).
pub(crate) const PURCHASE: Variance = Variance {
    label: "Purchase Price Variance",
    item_field: "purchase_price_variance_account",
    company_field: "default_purchase_price_variance_account",
};

/// Selisih biaya produksi (`get_manufacturing_variance_account`).
pub(crate) const MANUFACTURING: Variance = Variance {
    label: "Manufacturing Variance",
    item_field: "manufacturing_variance_account",
    company_field: "default_manufacturing_variance_account",
};

impl Variance {
    pub(crate) fn account(&self, ctx: &mut Ctx<'_>, item_code: &str, company: &str) -> Result<String> {
        if let Some(account) = item_default(ctx, item_code, company, self.item_field)? {
            return Ok(account);
        }
        let account = text(&row_of(ctx, "Company", company)?, self.company_field).to_string();
        if account.is_empty() {
            return throw(format!(
                "Please set a {0} Account for Item {item_code} or a Default {0} Account in Company {company}.",
                self.label
            ));
        }
        Ok(account)
    }
}

/// Argumen `get_standard_cost_items`.
#[derive(Debug, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct StandardCostItemArgs {
    #[serde(default)]
    txt: String,
    #[serde(default)]
    start: Value,
    #[serde(default)]
    page_len: Value,
    #[serde(default)]
    filters: Value,
}

/// `get_standard_cost_items`: item stok aktif yang metode valuasi efektifnya Standard Cost.
pub fn get_standard_cost_items(ctx: &mut Ctx<'_>, args: StandardCostItemArgs) -> Result<Vec<[String; 2]>> {
    if !ctx.flags.ignore_permissions {
        permissions::check(ctx, DOCTYPE, Perm::Read, None)?;
    }
    let filters = match &args.filters {
        Value::String(json) if !json.is_empty() => serde_json::from_str(json)?,
        other => other.clone(),
    };
    let company = filters
        .get("company")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let allowed = allowed_companies(ctx, DOCTYPE)?;
    if !company.is_empty() && allowed.as_ref().is_some_and(|a| !a.contains(&company)) {
        return Err(Error::PermissionDenied(format!("Not permitted for {company}")));
    }
    let txt = args.txt.to_lowercase();
    let mut names = Vec::new();
    for item in ctx.store.find("Item", &[("is_stock_item", Value::from(1))])? {
        let name = text(&item, "name").to_string();
        let title = text(&item, "item_name").to_string();
        if flag(&item, "disabled")
            || flag(&item, "has_variants")
            || !(name.to_lowercase().contains(&txt) || title.to_lowercase().contains(&txt))
            || valuation_method_name(ctx, &item, &company)? != "Standard Cost"
        {
            continue;
        }
        names.push((!name.to_lowercase().contains(&txt), name, title));
    }
    names.sort();
    // item yang dibatasi company hanya tampil bila diizinkan salah satu company yang berlaku
    let companies = if company.is_empty() {
        allowed.unwrap_or_default()
    } else {
        vec![company]
    };
    if !companies.is_empty() {
        let all = names.iter().map(|(_, n, _)| n.clone()).collect();
        let mut blocked: Option<Vec<String>> = None;
        for company in &companies {
            let here = blocked_masters(ctx, "Item", &all, company)?;
            blocked = Some(match blocked {
                None => here,
                Some(before) => before.into_iter().filter(|n| here.contains(n)).collect(),
            });
        }
        let blocked = blocked.unwrap_or_default();
        names.retain(|(_, n, _)| !blocked.contains(n));
    }
    let start = usize::try_from(cint(&args.start, 0)).unwrap_or(0);
    let length = usize::try_from(cint(&args.page_len, 20)).unwrap_or(20);
    Ok(names
        .into_iter()
        .skip(start)
        .take(length)
        .map(|(_, name, title)| [name, title])
        .collect())
}

/// Metode valuasi efektif sebagai teks, termasuk yang belum didukung ledger.
fn valuation_method_name(ctx: &mut Ctx<'_>, item: &Row, company: &str) -> Result<String> {
    let own = text(item, "valuation_method");
    if !own.is_empty() {
        return Ok(own.to_string());
    }
    Ok(if company.is_empty() {
        frappe_core::single::get_value(ctx, "Stock Settings", "valuation_method")?
            .as_str()
            .unwrap_or("")
            .to_string()
    } else {
        text(&row_of(ctx, "Company", company)?, "valuation_method").to_string()
    })
}

pub(crate) fn register(reg: &mut Registry) {
    reg.whitelist(
        "erpnext.stock.doctype.item_standard_cost.item_standard_cost.get_standard_cost_items",
        Method::new(get_standard_cost_items),
    );
}
