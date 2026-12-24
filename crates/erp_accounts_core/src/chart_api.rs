//! Endpoint bagan akun (ACC-09-006, `utils.get_coa`): bagan standar dan pohon akun company yang sudah ada.
//! Bagan per negara (`verified/*.json`) belum tersedia.

use frappe_core::meta::serde_json::{Map, Value, json};
use frappe_core::method::Method;
use frappe_core::store::Row;
use frappe_core::{Ctx, Error, Perm, Registry, Result, permissions};

use crate::chart::{Node, standard_chart};

const TEMPLATES: [&str; 2] = ["Standard", "Standard with Numbers"];

/// Field milik akun dalam bentuk dict; kunci lain adalah nama anak.
const METADATA: &[&str] = &[
    "account_name",
    "account_number",
    "account_type",
    "account_category",
    "root_type",
    "is_group",
    "tax_rate",
    "account_currency",
];

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

/// `get_chart` bentuk dict dari bagan standar.
fn as_dict(nodes: &[Node]) -> Map<String, Value> {
    nodes
        .iter()
        .map(|Node(name, meta, children)| {
            let mut account = meta.clone();
            account.extend(as_dict(children));
            (name.clone(), Value::Object(account))
        })
        .collect()
}

/// `get_account_tree_from_existing_company`.
fn company_tree(ctx: &mut Ctx<'_>, company: &str) -> Result<Map<String, Value>> {
    let doc = frappe_core::store::get(ctx.store, "Company", company)?;
    let Some(doc) = doc else {
        return Err(Error::validation(format!("Company {company} does not exist")));
    };
    permissions::require(ctx, "Company", Perm::Read, Some(&doc))?;
    let mut accounts = ctx.store.find("Account", &[("company", Value::from(company))])?;
    accounts.sort_by_key(|a| a.get("lft").map_or(0, |v| frappe_core::num::cint(v, 0)));
    Ok(subtree(&accounts, None))
}

fn subtree(accounts: &[Row], parent: Option<&Row>) -> Map<String, Value> {
    let name = parent.map_or("", |p| text(p, "name"));
    let mut tree = Map::new();
    for child in accounts.iter().filter(|a| text(a, "parent_account") == name) {
        let mut node = Map::new();
        for key in ["account_number", "account_type", "account_currency"] {
            if !text(child, key).is_empty() {
                node.insert(key.into(), Value::from(text(child, key)));
            }
        }
        if child
            .get("tax_rate")
            .is_some_and(|v| !frappe_core::num::flt(v).is_zero())
        {
            node.insert("tax_rate".into(), child["tax_rate"].clone());
        }
        if parent.is_none() {
            node.insert("root_type".into(), Value::from(text(child, "root_type")));
        }
        let below = subtree(accounts, Some(child));
        if below.is_empty()
            && child
                .get("is_group")
                .is_some_and(|v| frappe_core::num::cint(v, 0) != 0)
        {
            node.insert("is_group".into(), Value::from(1));
        }
        node.extend(below);
        tree.insert(text(child, "account_name").to_string(), Value::Object(node));
    }
    tree
}

/// Satu baris pohon: nama dengan nomor akun, induk, dan apakah bisa dibuka.
fn line(name: &str, number: Option<&Value>, parent: Option<&str>, expandable: bool) -> (String, Value) {
    let number = number.map_or_else(String::new, |v| {
        v.as_str().map_or_else(|| v.to_string(), |s| s.trim().to_string())
    });
    let value = if number.is_empty() {
        name.to_string()
    } else {
        format!("{number} - {name}")
    };
    let row = json!({"parent_account": parent, "expandable": expandable, "value": value});
    (value, row)
}

fn is_group(meta: &Map<String, Value>, has_children: bool) -> bool {
    meta.get("is_group")
        .is_some_and(|v| frappe_core::num::cint(v, 0) != 0)
        || has_children
}

/// `build_tree_from_json` dari bagan standar (urutan bagan dipertahankan).
fn from_nodes(nodes: &[Node], parent: Option<&str>, out: &mut Vec<Value>) {
    for Node(name, meta, children) in nodes {
        let expandable = is_group(meta, !children.is_empty());
        let (value, row) = line(name, meta.get("account_number"), parent, expandable);
        out.push(row);
        from_nodes(children, Some(&value), out);
    }
}

fn from_dict(chart: &Map<String, Value>, parent: Option<&str>, out: &mut Vec<Value>) {
    for (name, child) in chart {
        let Some(child) = child.as_object().filter(|_| !METADATA.contains(&name.as_str())) else {
            continue;
        };
        let has_children = child.keys().any(|k| !METADATA.contains(&k.as_str()));
        let expandable = is_group(child, has_children);
        let (value, row) = line(name, child.get("account_number"), parent, expandable);
        out.push(row);
        from_dict(child, Some(&value), out);
    }
}

fn tree_of(template: &str) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    from_nodes(&standard_chart(template)?, None, &mut out);
    Ok(out)
}

fn names_of(nodes: &[Node], out: &mut Vec<String>) {
    for Node(name, _, children) in nodes {
        out.push(name.clone());
        names_of(children, out);
    }
}

pub fn register(reg: &mut Registry) {
    const PATH: &str = "erpnext.accounts.doctype.account.chart_of_accounts.chart_of_accounts";
    reg.whitelist(
        &format!("{PATH}.get_chart"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let company = text(&args, "existing_company");
            let chart = if company.is_empty() {
                as_dict(&standard_chart(text(&args, "chart_template"))?)
            } else {
                company_tree(ctx, company)?
            };
            Ok(Value::Object(chart))
        }),
    );
    reg.whitelist(
        &format!("{PATH}.get_charts_for_country"),
        Method::new(|_: &mut Ctx<'_>, _: Row| Ok(json!(TEMPLATES))),
    );
    reg.whitelist(
        &format!("{PATH}.validate_bank_account"),
        Method::new(|_: &mut Ctx<'_>, args: Row| {
            let mut names = Vec::new();
            names_of(&standard_chart(text(&args, "coa"))?, &mut names);
            Ok(Value::from(
                names.iter().any(|n| n == text(&args, "bank_account")),
            ))
        }),
    );
    reg.whitelist(
        &format!("{PATH}.build_tree_from_json"),
        Method::new(|_: &mut Ctx<'_>, args: Row| {
            let rows = match args.get("chart_data").and_then(Value::as_object) {
                Some(chart) => {
                    let mut out = Vec::new();
                    from_dict(chart, None, &mut out);
                    out
                }
                None => tree_of(text(&args, "chart_template"))?,
            };
            Ok(Value::Array(rows))
        }),
    );
    reg.whitelist(
        "erpnext.accounts.utils.get_coa",
        Method::new(|_: &mut Ctx<'_>, args: Row| {
            let root = args.get("is_root").is_some_and(|v| {
                v.as_bool()
                    .unwrap_or_else(|| matches!(v.as_str(), Some("true" | "1")))
            });
            let parent = if root { "" } else { text(&args, "parent") };
            let rows: Vec<Value> = tree_of(text(&args, "chart"))?
                .into_iter()
                .filter(|r| r.get("parent_account").and_then(Value::as_str).unwrap_or("") == parent)
                .collect();
            Ok(Value::Array(rows))
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_tree_keeps_chart_order() -> Result<()> {
        let rows = tree_of("Standard")?;
        assert_eq!(rows[0]["value"], "Application of Funds (Assets)");
        assert_eq!(rows[1]["parent_account"], "Application of Funds (Assets)");
        assert_eq!(rows[1]["expandable"], true);
        let numbered = tree_of("Standard with Numbers")?;
        assert!(numbered[0]["value"].as_str().is_some_and(|v| v.contains(" - ")));
        Ok(())
    }
}
