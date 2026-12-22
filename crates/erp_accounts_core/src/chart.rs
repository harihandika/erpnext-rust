//! Bagan akun (ACC-04-016, ACC-04-019). Port `chart_of_accounts.py`: membuat pohon Account satu company dari
//! bagan standar ERPNext atau bagan sendiri.
//!
//! Data bagan standar ada di `charts/` (dibangkitkan `tools/golden/chart_of_accounts.py`). Belum: bagan per negara
//! (`verified/*.json`, `unverified/*.json`), bagan dari company lain, dan importer.

use frappe_core::document;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{self, Map, Value};
use frappe_core::num::{cint, flt};
use frappe_core::{Ctx, Error, Result, store};

use crate::controllers::company_row;
use crate::{Account, AccountCategory};

/// Satu akun bagan: `[nama, {account_type, ...}, [anak]]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct Node(pub String, pub Map<String, Value>, pub Vec<Node>);

/// Bagan standar ERPNext: `"Standard"` atau `"Standard with Numbers"`.
pub fn standard_chart(template: &str) -> Result<Vec<Node>> {
    let data = match template {
        "Standard" => include_str!("../charts/standard.json"),
        "Standard with Numbers" => include_str!("../charts/standard_with_numbers.json"),
        other => {
            return Err(Error::validation(format!(
                "Chart of Accounts template {other} is not available yet"
            )));
        }
    };
    Ok(serde_json::from_str(data)?)
}

fn text<'v>(meta: &'v Map<String, Value>, key: &str) -> Option<&'v str> {
    meta.get(key).and_then(Value::as_str).filter(|v| !v.is_empty())
}

struct Builder<'c> {
    company: &'c str,
    currency: String,
    /// `account_name_in_db` yang sudah dipakai, untuk akhiran nama ganda.
    used: Vec<String>,
    created: Vec<String>,
}

impl Builder<'_> {
    fn import(
        &mut self,
        ctx: &mut Ctx<'_>,
        nodes: &[Node],
        parent: Option<&str>,
        root_type: &str,
    ) -> Result<()> {
        for Node(name, meta, children) in nodes {
            let root_type = if parent.is_none() {
                text(meta, "root_type").unwrap_or(root_type)
            } else {
                root_type
            };
            let number = meta.get("account_number").map_or_else(String::new, |v| {
                v.as_str().map_or_else(|| v.to_string(), |s| s.trim().to_string())
            });
            let key = if number.is_empty() {
                name.trim().to_lowercase()
            } else {
                format!("{number} - {}", name.trim().to_lowercase())
            };
            let count = self.used.iter().filter(|u| **u == key).count();
            let account_name = if count > 0 {
                format!("{name} {count}")
            } else {
                name.clone()
            };
            // `identify_is_group`
            let is_group = match meta.get("is_group") {
                Some(v) if cint(v, 0) != 0 => true,
                _ => !children.is_empty(),
            };
            let balance = matches!(root_type, "Asset" | "Liability" | "Equity");
            if let Some(category) = text(meta, "account_category") {
                ensure_category(ctx, category)?;
            }
            let mut account = Account {
                account_name: Some(account_name),
                company: Some(self.company.to_string()),
                parent_account: parent.map(str::to_string),
                is_group,
                root_type: (!root_type.is_empty()).then(|| root_type.to_string()),
                report_type: Some(
                    if balance {
                        "Balance Sheet"
                    } else {
                        "Profit and Loss"
                    }
                    .into(),
                ),
                account_number: (!number.is_empty()).then_some(number),
                account_type: text(meta, "account_type").map(str::to_string),
                account_category: text(meta, "account_category").map(str::to_string),
                account_currency: Some(self.currency.clone()),
                tax_rate: meta.get("tax_rate").map_or(Decimal::ZERO, flt),
                ..Account::default()
            };
            let ignore_mandatory = parent.is_none();
            ctx.with_flags(
                |f| {
                    f.ignore_permissions = true;
                    f.ignore_mandatory |= ignore_mandatory;
                },
                |ctx| document::insert(ctx, &mut account),
            )?;
            self.used.push(key);
            self.created.push(account.base.name.clone());
            self.import(ctx, children, Some(&account.base.name), root_type)?;
        }
        Ok(())
    }
}

/// `import_account_categories`: kategori yang dipakai bagan dibuat bila belum ada.
fn ensure_category(ctx: &mut Ctx<'_>, category: &str) -> Result<()> {
    if store::get(ctx.store, AccountCategory::DOCTYPE, category)?.is_some() {
        return Ok(());
    }
    let mut doc = AccountCategory {
        account_category_name: Some(category.to_string()),
        ..AccountCategory::default()
    };
    ctx.with_flags(
        |f| f.ignore_permissions = true,
        |ctx| document::insert(ctx, &mut doc),
    )
}

/// `create_charts(company, ...)`: buat semua akun dalam satu transaksi; mengembalikan nama akun berurutan.
pub fn create_chart(ctx: &mut Ctx<'_>, company: &str, chart: &[Node]) -> Result<Vec<String>> {
    let row = company_row(ctx, company)?;
    let currency = row
        .get("default_currency")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    ctx.transaction(|ctx| {
        let mut builder = Builder {
            company,
            currency: currency.clone(),
            used: Vec::new(),
            created: Vec::new(),
        };
        builder.import(ctx, chart, None, "")?;
        Ok(builder.created)
    })
}
