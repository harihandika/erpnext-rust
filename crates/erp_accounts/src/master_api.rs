//! Endpoint master dan utilitas Accounts: `account.py` (ACC-09-005), `cost_center.py` (ACC-09-023),
//! `party_link.py` (ACC-09-036), `monthly_distribution.py` (ACC-09-034), `journal_entry_template.py`
//! (ACC-09-031), `share_transfer.py` (ACC-09-058), `subscription_plan.py` (ACC-09-060), `taxes.py` (ACC-09-066),
//! `payment_schedule.py` (ACC-09-065), aksi hold `purchase_invoice.py` (ACC-09-052), dan sebagian `utils.py`
//! (ACC-09-067).
//!
//! Belum: merge account, sinkron nomor akun ke company anak, `get_coa`, `get_account_balances`.

use erp_accounts_core::controllers::get_fiscal_year;
use erp_accounts_core::{Account, CostCenter, MonthlyDistribution, PartyLink};
use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::method::Method;
use frappe_core::rename::{RenameOptions, rename};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Perm, Registry, Result, permissions};

use crate::common::{doc_arg, flag, float, json as number, object_arg, require, row_of, text, throw};
use crate::{JournalEntry, PurchaseInvoice};

fn arg(args: &Row, key: &str) -> String {
    args.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)))
}

fn parse_date(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value.get(..10).unwrap_or(value), "%Y-%m-%d").ok()
}

/// Nama dokumen dari `name` atau dokumen yang dikirim (`docs`).
fn target(args: &Row) -> Result<String> {
    Ok(match arg(args, "name") {
        n if n.is_empty() => arg(&doc_arg(args)?, "name"),
        n => n,
    })
}

fn children_of(ctx: &mut Ctx<'_>, doctype: &str, field: &str, name: &str) -> Result<bool> {
    let found = ctx.store.find(doctype, &[(field, Value::from(name))])?;
    Ok(found
        .iter()
        .any(|r| r.get("docstatus").map_or(0, |v| frappe_core::num::cint(v, 0)) != 2))
}

fn has_entries(ctx: &mut Ctx<'_>, field: &str, name: &str) -> Result<bool> {
    Ok(!ctx
        .store
        .find("GL Entry", &[(field, Value::from(name))])?
        .is_empty())
}

/// `convert_group_to_ledger` / `convert_ledger_to_group` pada Account.
fn convert_account(ctx: &mut Ctx<'_>, args: &Row, to_group: bool) -> Result<Value> {
    let name = target(args)?;
    require(ctx, Account::DOCTYPE, Perm::Write, &name)?;
    let mut account: Account = document::get(ctx, &name)?;
    if to_group {
        if has_entries(ctx, "account", &name)? {
            return throw("Account with existing transaction can not be converted to group.");
        }
        if !crate::common::s(&account.account_type).is_empty() {
            return throw("Cannot convert to Group because Account Type is selected.");
        }
    } else {
        if children_of(ctx, Account::DOCTYPE, "parent_account", &name)? {
            return throw("Account with child nodes cannot be converted to ledger");
        }
        if has_entries(ctx, "account", &name)? {
            return throw("Account with existing transaction cannot be converted to ledger");
        }
    }
    account.is_group = to_group;
    document::save(ctx, &mut account)?;
    Ok(Value::from(1))
}

fn convert_cost_center(ctx: &mut Ctx<'_>, args: &Row, to_group: bool) -> Result<Value> {
    let name = target(args)?;
    require(ctx, CostCenter::DOCTYPE, Perm::Write, &name)?;
    let mut center: CostCenter = document::get(ctx, &name)?;
    center.is_group = to_group;
    document::save(ctx, &mut center)?;
    Ok(Value::from(1))
}

/// `{nomor} - {nama} - {singkatan company}`.
fn numbered_name(ctx: &mut Ctx<'_>, number: &str, title: &str, company: &str) -> Result<String> {
    let abbr = text(&row_of(ctx, "Company", company)?, "abbr").to_string();
    Ok([number, title, abbr.as_str()]
        .into_iter()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" - "))
}

/// Nomor tidak boleh dipakai dokumen lain di company yang sama.
fn check_number(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    (field, value): (&str, &str),
    company: &str,
    own: &str,
) -> Result<()> {
    if value.is_empty() {
        return Ok(());
    }
    let filters = [(field, Value::from(value)), ("company", Value::from(company))];
    let used = ctx.store.find(doctype, &filters)?;
    match used.iter().find(|r| text(r, "name") != own) {
        Some(other) => throw(format!(
            "{doctype} Number {value} already used in {doctype} {}",
            text(other, "name")
        )),
        None => Ok(()),
    }
}

/// `update_account_number`: ganti nomor dan nama akun, lalu rename. Kembalikan nama baru bila berubah.
fn update_account_number(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let name = arg(args, "name");
    require(ctx, Account::DOCTYPE, Perm::Write, &name)?;
    let row = row_of(ctx, Account::DOCTYPE, &name)?;
    let company = text(&row, "company").to_string();
    let subsidiaries = [("parent_company", Value::from(company.as_str()))];
    if !ctx.store.find("Company", &subsidiaries)?.is_empty() {
        return throw("Updating account numbers in a group company is not supported yet");
    }
    let number_value = arg(args, "account_number").trim().to_string();
    let title = arg(args, "account_name").trim().to_string();
    if title.is_empty() {
        return throw("Account Name is mandatory");
    }
    check_number(
        ctx,
        Account::DOCTYPE,
        ("account_number", &number_value),
        &company,
        &name,
    )?;
    let values = [
        ("account_number", Value::from(number_value.as_str())),
        ("account_name", Value::from(title.as_str())),
    ];
    store::set_value(ctx.store, Account::DOCTYPE, &name, &values)?;
    let new_name = numbered_name(ctx, &number_value, &title, &company)?;
    if new_name == name {
        return Ok(Value::Null);
    }
    Ok(Value::from(rename::<Account>(
        ctx,
        &name,
        &new_name,
        RenameOptions::default(),
    )?))
}

/// `update_cost_center`.
fn update_cost_center(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let name = arg(args, "docname");
    require(ctx, CostCenter::DOCTYPE, Perm::Write, &name)?;
    let company = arg(args, "company");
    let number_value = arg(args, "cost_center_number").trim().to_string();
    let title = arg(args, "cost_center_name").trim().to_string();
    check_number(
        ctx,
        CostCenter::DOCTYPE,
        ("cost_center_number", &number_value),
        &company,
        &name,
    )?;
    let values = [
        ("cost_center_number", Value::from(number_value.as_str())),
        ("cost_center_name", Value::from(title.as_str())),
    ];
    store::set_value(ctx.store, CostCenter::DOCTYPE, &name, &values)?;
    let new_name = numbered_name(ctx, &number_value, &title, &company)?;
    if new_name == name {
        return Ok(Value::Null);
    }
    let options = RenameOptions {
        merge: args
            .get("merge")
            .is_some_and(|v| frappe_core::num::cint(v, 0) != 0),
        ..RenameOptions::default()
    };
    Ok(Value::from(rename::<CostCenter>(ctx, &name, &new_name, options)?))
}

/// `get_root_company`: leluhur teratas sebuah company.
fn root_company(ctx: &mut Ctx<'_>, company: &str) -> Result<Vec<String>> {
    let mut current = company.to_string();
    let mut seen = vec![current.clone()];
    loop {
        let parent = text(&row_of(ctx, "Company", &current)?, "parent_company").to_string();
        if parent.is_empty() || seen.contains(&parent) {
            break;
        }
        seen.push(parent.clone());
        current = parent;
    }
    Ok(if current == company {
        Vec::new()
    } else {
        vec![current]
    })
}

/// `add_ac` / `add_cc`: simpul baru dari pohon.
fn add_node<T: Controller>(ctx: &mut Ctx<'_>, args: &Row, parent_field: &str) -> Result<Value> {
    require(ctx, T::DOCTYPE, Perm::Create, "")?;
    let mut values = args.clone();
    values.remove("ignore_permissions");
    values.remove("cmd");
    let parent = match arg(&values, parent_field) {
        p if p.is_empty() => arg(&values, "parent"),
        p => p,
    };
    let root = values
        .get("is_root")
        .is_some_and(|v| frappe_core::num::cint(v, 0) != 0);
    let company = arg(&values, "company");
    let parent = if parent == company && parent_field == "parent_cost_center" {
        format!("{parent} - {}", text(&row_of(ctx, "Company", &company)?, "abbr"))
    } else {
        parent
    };
    let parent = if root { Value::Null } else { Value::from(parent) };
    values.insert(parent_field.into(), parent);
    let mut doc: T = serde_json::from_value(Value::Object(values.into_iter().collect()))?;
    let kept = ctx.flags.ignore_mandatory;
    ctx.flags.ignore_mandatory = kept || root;
    let inserted = document::insert(ctx, &mut doc);
    ctx.flags.ignore_mandatory = kept;
    inserted?;
    Ok(Value::from(doc.base().name.clone()))
}

/// `get_children` pohon Account/Cost Center.
fn tree_children(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let doctype = arg(args, "doctype");
    if !matches!(doctype.as_str(), "Account" | "Cost Center") {
        return throw("Invalid document type");
    }
    require(ctx, &doctype, Perm::Read, "")?;
    let parent_field = format!("parent_{}", doctype.to_lowercase().replace(' ', "_"));
    let (parent, company) = (arg(args, "parent"), arg(args, "company"));
    let root = args
        .get("is_root")
        .is_some_and(|v| v.as_str() == Some("true") || frappe_core::num::cint(v, 0) != 0);
    let include_disabled = args
        .get("include_disabled")
        .is_some_and(|v| v.as_str() == Some("true") || frappe_core::num::cint(v, 0) != 0);
    let mut rows: Vec<Row> = ctx
        .store
        .find(&doctype, &[])?
        .into_iter()
        .filter(|r| {
            let docstatus = r.get("docstatus").map_or(0, |v| frappe_core::num::cint(v, 0));
            docstatus < 2
                && (include_disabled || !flag(r, "disabled"))
                && if root {
                    text(r, &parent_field).is_empty() && text(r, "company") == company
                } else {
                    text(r, &parent_field) == parent
                }
        })
        .collect();
    rows.sort_by(|a, b| text(a, "name").cmp(text(b, "name")));
    let extra: &[&str] = if doctype == "Account" {
        &[
            "root_type",
            "account_name",
            "account_number",
            "account_currency",
            "freeze_account",
            "report_type",
        ]
    } else {
        &["cost_center_name", "cost_center_number"]
    };
    Ok(Value::Array(
        rows.iter()
            .map(|r| {
                let mut node = json!({"value": r.get("name"), "expandable": r.get("is_group")});
                for key in extra {
                    node[*key] = r.get(*key).cloned().unwrap_or(Value::Null);
                }
                if include_disabled {
                    node["disabled"] = r.get("disabled").cloned().unwrap_or(Value::Null);
                }
                if !root {
                    node["parent"] = Value::from(parent.as_str());
                }
                node
            })
            .collect(),
    ))
}

/// Tanggal tahan faktur pembelian harus di masa depan.
fn check_release_date(ctx: &Ctx<'_>, value: &str) -> Result<Value> {
    let date = parse_date(value);
    if date.is_some_and(|d| ctx.now().date() >= d) {
        return throw("Release date must be in the future");
    }
    Ok(date.map_or(Value::Null, |d| Value::from(d.to_string())))
}

fn hold_invoice(ctx: &mut Ctx<'_>, args: &Row, action: &str) -> Result<Value> {
    let name = target(args)?;
    require(ctx, PurchaseInvoice::DOCTYPE, Perm::Write, &name)?;
    let invoice = row_of(ctx, PurchaseInvoice::DOCTYPE, &name)?;
    let release = arg(args, "release_date");
    let values: Vec<(&str, Value)> = match action {
        "block" => {
            if num(&invoice, "outstanding_amount") <= 0.0 {
                return throw("Purchase Invoice without any outstanding amount cannot be held.");
            }
            vec![
                ("on_hold", Value::from(1)),
                ("hold_comment", Value::from(arg(args, "hold_comment"))),
                ("release_date", check_release_date(ctx, &release)?),
            ]
        }
        "release_date" => {
            if !flag(&invoice, "on_hold") {
                return throw("Invoice is not blocked. Block the invoice to change the release date.");
            }
            vec![("release_date", check_release_date(ctx, &release)?)]
        }
        _ => vec![("on_hold", Value::from(0)), ("release_date", Value::Null)],
    };
    store::set_value(ctx.store, PurchaseInvoice::DOCTYPE, &name, &values)?;
    Ok(Value::Null)
}

fn tax_template_rows(ctx: &mut Ctx<'_>, master: &str, name: &str) -> Result<Value> {
    if !matches!(
        master,
        "Sales Taxes and Charges Template" | "Purchase Taxes and Charges Template"
    ) {
        return throw("Invalid Tax Master");
    }
    if name.is_empty() {
        return Ok(Value::Null);
    }
    require(ctx, master, Perm::Read, name)?;
    let rows = erp_transactions::set_missing::get_taxes_and_charges(ctx, master, name)?;
    Ok(Value::Array(rows.into_iter().map(Value::Object).collect()))
}

fn default_taxes(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let company = arg(args, "company");
    if company.is_empty() {
        return Ok(json!({}));
    }
    let master = arg(args, "master_doctype");
    let template = arg(args, "tax_template");
    if !template.is_empty() && text(&row_of(ctx, &master, &template)?, "company") == company {
        return Ok(Value::Null);
    }
    let default = ctx
        .store
        .find(&master, &[("company", Value::from(company.as_str()))])?
        .iter()
        .find(|r| flag(r, "is_default"))
        .map(|r| text(r, "name").to_string())
        .unwrap_or_default();
    let taxes = tax_template_rows(ctx, &master, &default)?;
    let name = (!default.is_empty()).then_some(default);
    Ok(json!({"taxes_and_charges": name, "taxes": taxes}))
}

type Handler = fn(&mut Ctx<'_>, Row) -> Result<Value>;

pub fn register(reg: &mut Registry) {
    const ACCOUNT: &str = "erpnext.accounts.doctype.account.account";
    const CENTER: &str = "erpnext.accounts.doctype.cost_center.cost_center";
    const UTILS: &str = "erpnext.accounts.utils";
    const INVOICE: &str = "erpnext.accounts.doctype.purchase_invoice.purchase_invoice";
    const TAXES: &str = "erpnext.accounts.services.taxes";
    const SCHEDULE: &str = "erpnext.accounts.services.payment_schedule";
    let endpoints: [(&str, &str, Handler); 27] = [
        (ACCOUNT, "convert_group_to_ledger", |ctx, args| {
            convert_account(ctx, &args, false)
        }),
        (ACCOUNT, "convert_ledger_to_group", |ctx, args| {
            convert_account(ctx, &args, true)
        }),
        (ACCOUNT, "update_account_number", |ctx, args| {
            update_account_number(ctx, &args)
        }),
        (ACCOUNT, "get_root_company", |ctx, args| {
            require(ctx, "Company", Perm::Read, "")?;
            Ok(json!(root_company(ctx, &arg(&args, "company"))?))
        }),
        (ACCOUNT, "get_parent_account", |ctx, args| {
            require(ctx, Account::DOCTYPE, Perm::Read, "")?;
            let company = arg(&object_arg(&args, "filters")?, "company");
            let txt = arg(&args, "txt").to_lowercase();
            let mut names: Vec<String> = ctx
                .store
                .find(Account::DOCTYPE, &[("company", Value::from(company))])?
                .iter()
                .filter(|r| flag(r, "is_group") && text(r, "name").to_lowercase().contains(&txt))
                .map(|r| text(r, "name").to_string())
                .collect();
            names.sort();
            Ok(Value::Array(names.iter().map(|n| json!([n])).collect()))
        }),
        (CENTER, "convert_group_to_ledger", |ctx, args| {
            convert_cost_center(ctx, &args, false)
        }),
        (CENTER, "convert_ledger_to_group", |ctx, args| {
            convert_cost_center(ctx, &args, true)
        }),
        (UTILS, "update_cost_center", |ctx, args| {
            update_cost_center(ctx, &args)
        }),
        (UTILS, "add_ac", |ctx, args| {
            add_node::<Account>(ctx, &args, "parent_account")
        }),
        (UTILS, "add_cc", |ctx, args| {
            add_node::<CostCenter>(ctx, &args, "parent_cost_center")
        }),
        (UTILS, "get_children", |ctx, args| tree_children(ctx, &args)),
        (UTILS, "get_companies", |ctx, _| {
            let mut names: Vec<String> = permissions::get_list(ctx, "Company", &[])?
                .iter()
                .map(|r| text(r, "name").to_string())
                .collect();
            names.sort();
            Ok(json!(names))
        }),
        (UTILS, "get_company_default", |ctx, args| {
            let (company, field) = (arg(&args, "company"), arg(&args, "fieldname"));
            require(ctx, "Company", Perm::Read, &company)?;
            let value = row_of(ctx, "Company", &company)?.get(&field).cloned();
            let empty = value
                .as_ref()
                .is_none_or(|v| v.is_null() || v.as_str() == Some(""));
            let strict = args
                .get("ignore_validation")
                .is_none_or(|v| frappe_core::num::cint(v, 0) == 0);
            if empty && strict {
                return throw(format!("Please set default {field} in Company {company}"));
            }
            Ok(value.unwrap_or(Value::Null))
        }),
        (UTILS, "get_fiscal_year", |ctx, args| {
            require(ctx, "Fiscal Year", Perm::Read, "")?;
            let date = parse_date(&arg(&args, "date")).unwrap_or(ctx.now().date());
            let company = arg(&args, "company");
            let company = (!company.is_empty()).then_some(company.as_str());
            let (name, start, end) = get_fiscal_year(ctx, date, company)?;
            Ok(json!([name, start.to_string(), end.to_string()]))
        }),
        (
            "erpnext.accounts.doctype.party_link.party_link",
            "create_party_link",
            |ctx, args| {
                require(ctx, PartyLink::DOCTYPE, Perm::Create, "")?;
                let primary_role = arg(&args, "primary_role");
                let secondary_role = if primary_role == "Supplier" {
                    "Customer"
                } else {
                    "Supplier"
                };
                let mut link: PartyLink = serde_json::from_value(json!({
                    "primary_role": primary_role, "primary_party": arg(&args, "primary_party"),
                    "secondary_role": secondary_role, "secondary_party": arg(&args, "secondary_party"),
                }))?;
                document::insert(ctx, &mut link)?;
                Ok(serde_json::to_value(link)?)
            },
        ),
        (
            "erpnext.accounts.doctype.monthly_distribution.monthly_distribution",
            "get_months",
            |ctx, args| {
                require(ctx, MonthlyDistribution::DOCTYPE, Perm::Write, "")?;
                let mut doc = doc_arg(&args)?;
                let months = [
                    "January",
                    "February",
                    "March",
                    "April",
                    "May",
                    "June",
                    "July",
                    "August",
                    "September",
                    "October",
                    "November",
                    "December",
                ];
                let mut rows = match doc.remove("percentages") {
                    Some(Value::Array(rows)) => rows,
                    _ => Vec::new(),
                };
                for (i, month) in months.into_iter().enumerate() {
                    rows.push(
                        json!({"month": month, "percentage_allocation": number(100.0 / 12.0),
                        "idx": i + 1}),
                    );
                }
                doc.insert("percentages".into(), Value::Array(rows));
                Ok(Value::Object(doc.into_iter().collect()))
            },
        ),
        (
            "erpnext.accounts.doctype.journal_entry_template.journal_entry_template",
            "get_naming_series",
            |ctx, _| {
                require(ctx, JournalEntry::DOCTYPE, Perm::Read, "")?;
                let meta = ctx.doctype(JournalEntry::DOCTYPE)?;
                let options = meta
                    .fields
                    .iter()
                    .find(|f| f.fieldname == "naming_series")
                    .and_then(|f| f.options.clone());
                Ok(json!(options))
            },
        ),
        (
            "erpnext.accounts.doctype.share_transfer.share_transfer",
            "make_jv_entry",
            |ctx, args| {
                require(ctx, JournalEntry::DOCTYPE, Perm::Create, "")?;
                let amount = number(num(&args, "amount"));
                Ok(json!({
                    "doctype": "Journal Entry", "voucher_type": "Journal Entry",
                    "company": arg(&args, "company"), "posting_date": ctx.now().date().to_string(),
                    "accounts": [
                        {"account": arg(&args, "account"), "debit_in_account_currency": amount,
                            "party_type": arg(&args, "debit_applicant_type"),
                            "party": arg(&args, "debit_applicant")},
                        {"account": arg(&args, "payment_account"), "credit_in_account_currency": amount,
                            "party_type": arg(&args, "credit_applicant_type"),
                            "party": arg(&args, "credit_applicant")},
                    ],
                }))
            },
        ),
        (INVOICE, "block_invoice", |ctx, args| {
            hold_invoice(ctx, &args, "block")
        }),
        (INVOICE, "unblock_invoice", |ctx, args| {
            hold_invoice(ctx, &args, "unblock")
        }),
        (INVOICE, "change_release_date", |ctx, args| {
            hold_invoice(ctx, &args, "release_date")
        }),
        (TAXES, "get_tax_rate", |ctx, args| {
            let account = arg(&args, "account_head");
            require(ctx, Account::DOCTYPE, Perm::Read, &account)?;
            let row = row_of(ctx, Account::DOCTYPE, &account)?;
            Ok(json!({"tax_rate": row.get("tax_rate"), "account_name": row.get("account_name")}))
        }),
        (TAXES, "get_taxes_and_charges", |ctx, args| {
            tax_template_rows(ctx, &arg(&args, "master_doctype"), &arg(&args, "master_name"))
        }),
        (TAXES, "get_default_taxes_and_charges", |ctx, args| {
            default_taxes(ctx, &args)
        }),
        (SCHEDULE, "get_payment_terms", |ctx, args| {
            let template = arg(&args, "terms_template");
            if !template.is_empty() {
                require(ctx, "Payment Terms Template", Perm::Read, &template)?;
            }
            let rows = erp_transactions::payment_schedule::get_payment_terms(
                ctx,
                &template,
                parse_date(&arg(&args, "posting_date")),
                num(&args, "grand_total"),
                num(&args, "base_grand_total"),
                parse_date(&arg(&args, "bill_date")),
            )?;
            Ok(Value::Array(rows.into_iter().map(Value::Object).collect()))
        }),
        (SCHEDULE, "get_payment_term_details", |ctx, args| {
            let name = arg(&args, "term");
            let term = if name.is_empty() {
                Value::Object(object_arg(&args, "term")?.into_iter().collect())
            } else {
                require(ctx, "Payment Term", Perm::Read, &name)?;
                Value::Object(row_of(ctx, "Payment Term", &name)?.into_iter().collect())
            };
            Ok(Value::Object(
                erp_transactions::payment_schedule::get_payment_term_details(
                    &term,
                    parse_date(&arg(&args, "posting_date")),
                    num(&args, "grand_total"),
                    num(&args, "base_grand_total"),
                    parse_date(&arg(&args, "bill_date")),
                    ctx.now().date(),
                ),
            ))
        }),
        (
            "erpnext.accounts.doctype.subscription_plan.subscription_plan",
            "get_plan_rate",
            |ctx, args| crate::subscription::plan_rate_endpoint(ctx, &args),
        ),
    ];
    for (path, name, handler) in endpoints {
        reg.whitelist(&format!("{path}.{name}"), Method::new(handler));
    }
}
