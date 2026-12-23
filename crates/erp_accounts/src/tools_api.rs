//! Endpoint alat Accounts: merge akun (`account.py`) dan Ledger Merge (ACC-09-032), `budget.py` (ACC-09-020),
//! `pos_settings.py` (ACC-09-046), `pos_profile.py` (ACC-09-045), `period_closing_voucher.py` (ACC-09-042,
//! tanpa selisih nilai stok), query `payment_order.py` (ACC-09-039), `currency_exchange_settings.py`
//! (ACC-09-024), `accounts_settings.py` (ACC-09-009), `accounting_dimension.py` (ACC-09-007),
//! `bulk_payment.py` (ACC-09-001), `tax_rule.py` (ACC-09-061), dan sebagian `party.py` (ACC-09-063).

use erp_accounts_core::{Account, LedgerMerge};
use erp_transactions::{party, set_missing};
use frappe_core::document;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{self, Map, Value, json};
use frappe_core::method::Method;
use frappe_core::rename::{RenameOptions, rename};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Perm, Registry, Result, permissions, single};

use crate::common::{flag, float, json as number, object_arg, require, row_of, text, throw};
use crate::{Budget, PaymentEntry, PaymentOrder};

fn arg(args: &Row, key: &str) -> String {
    args.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn optional(value: &str) -> Option<&str> {
    (!value.is_empty()).then_some(value)
}

fn date_arg(args: &Row, key: &str) -> Option<NaiveDate> {
    let value = arg(args, key);
    NaiveDate::parse_from_str(value.get(..10).unwrap_or(&value), "%Y-%m-%d").ok()
}

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)))
}

// ---- merge akun ----

/// `merge_account` (whitelist di `account.py`).
pub fn merge_account(ctx: &mut Ctx<'_>, old: &str, new: &str) -> Result<String> {
    let new_row = row_of(ctx, Account::DOCTYPE, new)?;
    if new_row.is_empty() {
        return throw(format!("Account {new} does not exist"));
    }
    require(ctx, Account::DOCTYPE, Perm::Write, new)?;
    require(ctx, Account::DOCTYPE, Perm::Write, old)?;
    let old_row = row_of(ctx, Account::DOCTYPE, old)?;
    let group = flag(&old_row, "is_group");
    let mut same = vec!["root_type", "company", "account_currency"];
    if !group {
        same.push("account_type");
    }
    if group != flag(&new_row, "is_group") || same.iter().any(|f| text(&old_row, f) != text(&new_row, f)) {
        return throw(
            "Merging is only possible if following properties are same in both records. Is Group, Root Type, Company, Account Currency and, for ledger accounts, Account Type",
        );
    }
    let must_be = text(&new_row, "balance_must_be").to_string();
    if !must_be.is_empty() && !group {
        let mut balance = 0.0;
        for account in [old, new] {
            for entry in ctx.store.find(
                "GL Entry",
                &[
                    ("account", Value::from(account)),
                    ("is_cancelled", Value::from(0)),
                ],
            )? {
                balance += num(&entry, "debit") - num(&entry, "credit");
            }
        }
        if (balance > 0.0 && must_be == "Credit") || (balance < 0.0 && must_be == "Debit") {
            return throw(format!(
                "Cannot merge into {new}. Its balance after the merge would be on the wrong side of {must_be}."
            ));
        }
    }
    // akun tujuan yang berada di bawah akun lama dipindahkan dulu ke induk akun lama
    let mut parent = text(&new_row, "parent_account").to_string();
    while group && !parent.is_empty() {
        if parent == old {
            let mut moved: Account = document::get(ctx, new)?;
            moved.parent_account = optional(text(&old_row, "parent_account")).map(str::to_string);
            document::save(ctx, &mut moved)?;
            break;
        }
        parent = text(&row_of(ctx, Account::DOCTYPE, &parent)?, "parent_account").to_string();
    }
    rename::<Account>(
        ctx,
        old,
        new,
        RenameOptions {
            force: true,
            merge: true,
        },
    )?;
    Ok(new.to_string())
}

/// `form_start_merge`: dijalankan langsung; baris gagal dibatalkan sendiri-sendiri.
fn start_merge(ctx: &mut Ctx<'_>, name: &str) -> Result<Value> {
    require(ctx, LedgerMerge::DOCTYPE, Perm::Write, name)?;
    let merge = row_of(ctx, LedgerMerge::DOCTYPE, name)?;
    let target = text(&merge, "account").to_string();
    let mut rows = ctx
        .store
        .find("Ledger Merge Accounts", &[("parent", Value::from(name))])?;
    rows.sort_by_key(|r| num(r, "idx") as i64);
    let total = rows.len();
    let mut successful = 0;
    for stored in rows {
        let row_name = text(&stored, "name").to_string();
        if flag(&stored, "merged") {
            successful += 1;
            continue;
        }
        let account = text(&stored, "account").to_string();
        let merged = ctx.transaction(|ctx| merge_account(ctx, &account, &target).map(|_| ()));
        if merged.is_ok() {
            store::set_value(
                ctx.store,
                "Ledger Merge Accounts",
                &row_name,
                &[("merged", Value::from(1))],
            )?;
            successful += 1;
        }
    }
    let status = if successful == total {
        "Success"
    } else if successful > 0 {
        "Partial Success"
    } else {
        "Error"
    };
    store::set_value(
        ctx.store,
        LedgerMerge::DOCTYPE,
        name,
        &[("status", Value::from(status))],
    )?;
    Ok(Value::from(true))
}

// ---- budget ----

/// `revise_budget`: batalkan bila tersubmit lalu buat draft salinan.
pub fn revise_budget(ctx: &mut Ctx<'_>, name: &str) -> Result<String> {
    let mut old: Budget = document::get(ctx, name)?;
    require(ctx, Budget::DOCTYPE, Perm::Write, name)?;
    if old.base.docstatus == frappe_core::meta::DocStatus::Submitted {
        document::cancel(ctx, &mut old)?;
    }
    let mut value = serde_json::to_value(&old)?;
    let Value::Object(map) = &mut value else {
        return throw("Invalid Budget");
    };
    for key in [
        "name",
        "docstatus",
        "amended_from",
        "creation",
        "modified",
        "owner",
        "modified_by",
    ] {
        map.remove(key);
    }
    for rows in map.values_mut() {
        if let Value::Array(rows) = rows {
            for row in rows {
                if let Value::Object(row) = row {
                    for key in ["name", "parent", "docstatus", "creation", "modified", "owner"] {
                        row.remove(key);
                    }
                }
            }
        }
    }
    map.insert("revision_of".into(), Value::from(name));
    let mut new: Budget = serde_json::from_value(value)?;
    document::insert(ctx, &mut new)?;
    Ok(new.base.name)
}

// ---- POS ----

/// `get_pos_search_field_options`: field Item yang bisa dicari di layar POS.
fn search_field_options(ctx: &mut Ctx<'_>) -> Result<Value> {
    const TYPES: [&str; 7] = [
        "Data",
        "Link",
        "Dynamic Link",
        "Long Text",
        "Select",
        "Small Text",
        "Text Editor",
    ];
    const EXCLUDED: [&str; 6] = [
        "naming_series",
        "item_code",
        "item_name",
        "stock_uom",
        "asset_naming_series",
        "default_material_request_type",
    ];
    require(ctx, "POS Settings", Perm::Read, "")?;
    let meta = ctx.doctype("Item")?;
    Ok(Value::Array(
        meta.fields
            .iter()
            .filter(|f| TYPES.contains(&f.fieldtype.as_str()) && !EXCLUDED.contains(&f.fieldname.as_str()))
            .map(|f| {
                let label = f.label.as_deref().unwrap_or_default();
                json!({"option": format!("{label} ({})", f.fieldname), "fieldname": f.fieldname})
            })
            .collect(),
    ))
}

/// `pos_profile_query`: profil milik pengguna, atau profil tanpa daftar pengguna.
fn pos_profile_query(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let filters = object_arg(args, "filters")?;
    let company = arg(&filters, "company");
    let txt = arg(args, "txt").to_lowercase();
    let user = ctx.user.clone();
    let mut mine = Vec::new();
    let mut open = Vec::new();
    for profile in permissions::get_list(ctx, "POS Profile", &[])? {
        let name = text(&profile, "name").to_string();
        let row = row_of(ctx, "POS Profile", &name)?;
        if text(&row, "company") != company || flag(&row, "disabled") || !name.to_lowercase().contains(&txt) {
            continue;
        }
        let users = ctx
            .store
            .find("POS Profile User", &[("parent", Value::from(name.as_str()))])?;
        if users.iter().any(|u| text(u, "user") == user) {
            mine.push(name);
        } else if users.iter().all(|u| text(u, "user").is_empty()) {
            open.push(name);
        }
    }
    let mut names = if mine.is_empty() { open } else { mine };
    names.sort();
    Ok(Value::Array(names.iter().map(|n| json!([n])).collect()))
}

// ---- Payment Order ----

/// `get_mop_query` / `get_supplier_query`: nilai unik satu kolom referensi order.
fn order_query(ctx: &mut Ctx<'_>, args: &Row, field: &str) -> Result<Value> {
    let parent = arg(&object_arg(args, "filters")?, "parent");
    if parent.is_empty() || row_of(ctx, PaymentOrder::DOCTYPE, &parent)?.is_empty() {
        return Ok(json!([]));
    }
    require(ctx, PaymentOrder::DOCTYPE, Perm::Read, &parent)?;
    let txt = arg(args, "txt").to_lowercase();
    let mut values: Vec<String> = ctx
        .store
        .find(
            "Payment Order Reference",
            &[("parent", Value::from(parent.as_str()))],
        )?
        .iter()
        .map(|r| text(r, field).to_string())
        .filter(|v| !v.is_empty() && v.to_lowercase().contains(&txt))
        .collect();
    values.sort();
    values.dedup();
    Ok(Value::Array(values.iter().map(|v| json!([v])).collect()))
}

// ---- pengaturan ----

fn api_endpoint(args: &Row) -> Value {
    let path = match arg(args, "service_provider").as_str() {
        "exchangerate.host" => "api.exchangerate.host/convert",
        "frankfurter.app" => "api.frankfurter.app/{transaction_date}",
        "frankfurter.dev" => "api.frankfurter.dev/v1/{transaction_date}",
        "frankfurter.dev - v2" => "api.frankfurter.dev/v2/rate/{from_currency}/{to_currency}",
        _ => return Value::Null,
    };
    let http = args
        .get("use_http")
        .is_some_and(|v| v.as_bool() == Some(true) || frappe_core::num::cint(v, 0) != 0);
    let protocol = if http { "http://" } else { "https://" };
    Value::from(format!("{protocol}{path}"))
}

/// `get_dimensions_for_user`: dimensi aktif dan bawaannya per company yang boleh dilihat.
fn dimensions_for_user(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let mut companies = Vec::new();
    for row in permissions::get_list(ctx, "Company", &[])? {
        companies.push(text(&row, "name").to_string());
    }
    let dimensions = ctx.store.find("Accounting Dimension", &[])?;
    let mut filters: Vec<Value> = dimensions
        .iter()
        .filter(|d| !flag(d, "disabled"))
        .map(|d| {
            json!({"label": text(d, "label"), "fieldname": text(d, "fieldname"),
                "document_type": text(d, "document_type")})
        })
        .collect();
    let extra = args.get("with_cost_center_and_project").is_some_and(|v| {
        v.as_bool() == Some(true) || v.as_str().is_some_and(|s| s.eq_ignore_ascii_case("true"))
    });
    if extra {
        filters.push(json!({"fieldname": "cost_center", "document_type": "Cost Center"}));
        filters.push(json!({"fieldname": "project", "document_type": "Project"}));
    }
    let mut defaults = Map::new();
    for detail in ctx.store.find("Accounting Dimension Detail", &[])? {
        let company = text(&detail, "company").to_string();
        let Some(dimension) = dimensions
            .iter()
            .find(|d| text(d, "name") == text(&detail, "parent"))
        else {
            continue;
        };
        if !companies.contains(&company) {
            continue;
        }
        if let Value::Object(entry) = defaults.entry(company).or_insert_with(|| json!({})) {
            entry.insert(
                text(dimension, "fieldname").into(),
                Value::from(text(&detail, "default_dimension")),
            );
        }
    }
    Ok(json!([filters, defaults]))
}

// ---- bulk payment ----

/// `_partition_payable_invoices`.
fn partition(ctx: &mut Ctx<'_>, args: &Row) -> Result<(Vec<Row>, Vec<Value>)> {
    require(ctx, PaymentEntry::DOCTYPE, Perm::Create, "")?;
    let listed = match args.get("invoices") {
        Some(Value::String(s)) if !s.is_empty() => serde_json::from_str(s)?,
        Some(other) => other.clone(),
        None => Value::Null,
    };
    let names: Vec<String> = listed
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|d| d.get("voucher_no").and_then(Value::as_str).map(str::to_string))
        .collect();
    let mut payable = Vec::new();
    let mut excluded = Vec::new();
    for name in names {
        let row = row_of(ctx, "Purchase Invoice", &name)?;
        let readable = !row.is_empty()
            && num(&row, "docstatus") == 1.0
            && crate::common::permitted(ctx, "Purchase Invoice", Perm::Read, &name)?;
        let reason = if !readable {
            "Not available"
        } else if flag(&row, "is_return") {
            "Debit Note"
        } else if flag(&row, "is_internal_supplier") {
            "Internal Transfer"
        } else if num(&row, "outstanding_amount") <= 0.0 {
            "Already Paid"
        } else {
            payable.push(row);
            continue;
        };
        excluded.push(json!({"voucher_no": name, "reason": reason}));
    }
    Ok((payable, excluded))
}

fn payable_invoices(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let (payable, excluded) = partition(ctx, args)?;
    let mut currency = Value::Null;
    let mut rows = Vec::new();
    for row in &payable {
        let company = row_of(ctx, "Company", text(row, "company"))?;
        let base = text(&company, "default_currency").to_string();
        let mut outstanding = num(row, "outstanding_amount");
        if text(row, "party_account_currency") != base {
            let rate = num(row, "conversion_rate");
            outstanding *= if rate == 0.0 { 1.0 } else { rate };
        }
        if currency.is_null() {
            currency = Value::from(base);
        }
        rows.push(
            json!({"voucher_no": text(row, "name"), "supplier": text(row, "supplier"),
            "party_account": text(row, "credit_to"), "outstanding": number(outstanding)}),
        );
    }
    Ok(json!({"payable": rows, "excluded": excluded, "currency": currency}))
}

/// `create_payment_entries`: satu draft per supplier dan akun hutang.
fn create_payments(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let (payable, excluded) = partition(ctx, args)?;
    if payable.is_empty() {
        return throw("None of the selected invoices are payable");
    }
    let mut groups: Vec<((String, String), Vec<String>)> = Vec::new();
    for row in &payable {
        let key = (
            text(row, "supplier").to_string(),
            text(row, "credit_to").to_string(),
        );
        let name = text(row, "name").to_string();
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, names)) => names.push(name),
            None => groups.push((key, vec![name])),
        }
    }
    let (mut created, mut failed) = (0, 0);
    for (_, names) in groups {
        let result = ctx.transaction(|ctx| grouped_payment(ctx, &names));
        match result {
            Ok(()) => created += 1,
            Err(Error::PermissionDenied(e)) => return Err(Error::PermissionDenied(e)),
            Err(_) => failed += 1,
        }
    }
    let mut message = format!("Created {created} draft Payment Entries");
    if !excluded.is_empty() {
        message.push_str(&format!(" — {} excluded (not payable)", excluded.len()));
    }
    if failed > 0 {
        message.push_str(&format!(" — {failed} failed"));
    }
    Ok(json!({"message": message, "created": created, "failed": failed}))
}

fn grouped_payment(ctx: &mut Ctx<'_>, names: &[String]) -> Result<()> {
    let mut entry: Option<PaymentEntry> = None;
    for name in names {
        let next = crate::payment_mapper::get_payment_entry(ctx, "Purchase Invoice", name, None, None)?;
        match &mut entry {
            None => entry = Some(next),
            Some(first) => {
                first.paid_amount += next.paid_amount;
                first.received_amount += next.received_amount;
                first.references.extend(next.references);
            }
        }
    }
    let Some(mut entry) = entry else {
        return throw("No outstanding amount for the selected invoice(s).");
    };
    if entry.references.iter().all(|r| r.allocated_amount.is_zero()) {
        return throw("No outstanding amount for the selected invoice(s).");
    }
    for (i, row) in entry.references.iter_mut().enumerate() {
        row.base.idx = i as i64 + 1;
    }
    ctx.flags.ignore_mandatory = true;
    let result = document::insert(ctx, &mut entry);
    ctx.flags.ignore_mandatory = false;
    result
}

// ---- pihak dan pajak ----

/// `get_address_tax_category`.
fn address_tax_category(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let mut category = arg(args, "tax_category");
    let (party_type, name) = (arg(args, "party_type"), arg(args, "party"));
    if category.is_empty() && !name.is_empty() {
        if matches!(party_type.as_str(), "Customer" | "Supplier") {
            require(ctx, &party_type, Perm::Read, &name)?;
            category = text(&row_of(ctx, &party_type, &name)?, "tax_category").to_string();
        }
        let profile = arg(args, "pos_profile");
        if category.is_empty() && !profile.is_empty() {
            category = text(&row_of(ctx, "POS Profile", &profile)?, "tax_category").to_string();
        }
    }
    let source = single::get_value(ctx, "Accounts Settings", "determine_address_tax_category_from")?;
    let address = if source.as_str() == Some("Shipping Address") {
        arg(args, "shipping_address")
    } else {
        arg(args, "billing_address")
    };
    if !address.is_empty() {
        require(ctx, "Address", Perm::Read, &address)?;
        let found = text(&row_of(ctx, "Address", &address)?, "tax_category").to_string();
        if !found.is_empty() {
            category = found;
        }
    }
    Ok(Value::from(category))
}

/// `get_tax_rule_party_details`: kolom alamat tagih dan kirim.
fn address_columns(
    ctx: &mut Ctx<'_>,
    args: &Row,
    party_type: &str,
    name: &str,
) -> Result<Vec<(String, String)>> {
    let mut billing = arg(args, "billing_address");
    let mut shipping = arg(args, "shipping_address");
    if billing.is_empty() && shipping.is_empty() {
        billing = set_missing::get_default_address(ctx, party_type, name)?.unwrap_or_default();
        shipping = set_missing::get_party_shipping_address(ctx, party_type, name)?.unwrap_or_default();
    }
    let mut out = Vec::new();
    for (prefix, address) in [("billing", billing), ("shipping", shipping)] {
        if address.is_empty() {
            continue;
        }
        require(ctx, "Address", Perm::Read, &address)?;
        let row = row_of(ctx, "Address", &address)?;
        for (suffix, source) in [
            ("city", "city"),
            ("county", "county"),
            ("state", "state"),
            ("zipcode", "pincode"),
            ("country", "country"),
        ] {
            out.push((format!("{prefix}_{suffix}"), text(&row, source).to_string()));
        }
    }
    Ok(out)
}

/// `set_taxes`: template pajak dari Tax Rule.
fn set_taxes(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let (party_type, name) = (arg(args, "party_type"), arg(args, "party"));
    let company = arg(args, "company");
    require(ctx, &party_type, Perm::Read, &name)?;
    let mut rule = vec![
        (party_type.to_ascii_lowercase(), name.clone()),
        ("company".to_string(), company),
    ];
    for key in ["tax_category", "customer_group", "supplier_group"] {
        let value = arg(args, key);
        if !value.is_empty() {
            rule.push((key.to_string(), value));
        }
    }
    let has_group = rule.iter().any(|(k, _)| k == "supplier_group");
    if party_type == "Supplier" && !name.is_empty() && !has_group {
        let group = text(&row_of(ctx, "Supplier", &name)?, "supplier_group").to_string();
        if !group.is_empty() {
            rule.push(("supplier_group".to_string(), group));
        }
    }
    rule.extend(address_columns(ctx, args, &party_type, &name)?);
    let sales = party_type == "Customer";
    rule.push((
        "tax_type".to_string(),
        if sales { "Sales" } else { "Purchase" }.to_string(),
    ));
    let date = date_arg(args, "posting_date");
    Ok(json!(set_missing::get_tax_template(ctx, date, &rule)?))
}

/// `tax_rule.get_party_details`.
fn tax_party_details(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let name = arg(args, "party");
    let party_type = match arg(args, "party_type").to_ascii_lowercase().as_str() {
        "supplier" => "Supplier",
        _ => "Customer",
    };
    require(ctx, party_type, Perm::Read, &name)?;
    let extra = object_arg(args, "args")?;
    let columns = address_columns(ctx, &extra, party_type, &name)?;
    Ok(Value::Object(
        columns.into_iter().map(|(k, v)| (k, Value::from(v))).collect(),
    ))
}

type Handler = fn(&mut Ctx<'_>, Row) -> Result<Value>;

pub fn register(reg: &mut Registry) {
    const ACCOUNT: &str = "erpnext.accounts.doctype.account.account";
    const PARTY: &str = "erpnext.accounts.party";
    const ORDER: &str = "erpnext.accounts.doctype.payment_order.payment_order";
    const BULK: &str = "erpnext.accounts.bulk_payment";
    const DIMENSION: &str = "erpnext.accounts.doctype.accounting_dimension.accounting_dimension";
    let endpoints: [(&str, &str, Handler); 18] = [
        (ACCOUNT, "merge_account", |ctx, args| {
            Ok(Value::from(merge_account(
                ctx,
                &arg(&args, "old"),
                &arg(&args, "new"),
            )?))
        }),
        (
            "erpnext.accounts.doctype.ledger_merge.ledger_merge",
            "form_start_merge",
            |ctx, args| start_merge(ctx, &arg(&args, "docname")),
        ),
        (
            "erpnext.accounts.doctype.budget.budget",
            "revise_budget",
            |ctx, args| Ok(Value::from(revise_budget(ctx, &arg(&args, "budget_name"))?)),
        ),
        (
            "erpnext.accounts.doctype.pos_settings.pos_settings",
            "get_pos_search_field_options",
            |ctx, _| search_field_options(ctx),
        ),
        (
            "erpnext.accounts.doctype.pos_profile.pos_profile",
            "pos_profile_query",
            |ctx, args| pos_profile_query(ctx, &args),
        ),
        (
            "erpnext.accounts.doctype.period_closing_voucher.period_closing_voucher",
            "get_period_start_end_date",
            |ctx, args| {
                require(ctx, "Period Closing Voucher", Perm::Read, "")?;
                let (start, end) = crate::period_closing::get_period_start_end_date(
                    ctx,
                    &arg(&args, "fiscal_year"),
                    &arg(&args, "company"),
                )?;
                Ok(json!([start.map(|d| d.to_string()), end.map(|d| d.to_string())]))
            },
        ),
        (ORDER, "get_mop_query", |ctx, args| {
            order_query(ctx, &args, "mode_of_payment")
        }),
        (ORDER, "get_supplier_query", |ctx, args| {
            order_query(ctx, &args, "supplier")
        }),
        (
            "erpnext.accounts.doctype.currency_exchange_settings.currency_exchange_settings",
            "get_api_endpoint",
            |_, args| Ok(api_endpoint(&args)),
        ),
        (
            "erpnext.accounts.doctype.accounts_settings.accounts_settings",
            "get_posting_date_confirmation",
            |ctx, _| {
                let value =
                    single::get_value(ctx, "Accounts Settings", "confirm_before_resetting_posting_date")?;
                Ok(Value::from(frappe_core::num::cint(&value, 0)))
            },
        ),
        (DIMENSION, "get_dimensions_for_user", |ctx, args| {
            dimensions_for_user(ctx, &args)
        }),
        (BULK, "get_payable_invoices", |ctx, args| {
            payable_invoices(ctx, &args)
        }),
        (BULK, "create_payment_entries", |ctx, args| {
            create_payments(ctx, &args)
        }),
        (
            "erpnext.accounts.doctype.tax_rule.tax_rule",
            "get_party_details",
            |ctx, args| tax_party_details(ctx, &args),
        ),
        (PARTY, "get_address_tax_category", |ctx, args| {
            address_tax_category(ctx, &args)
        }),
        (PARTY, "set_taxes", |ctx, args| set_taxes(ctx, &args)),
        (PARTY, "get_payment_terms_template", |ctx, args| {
            let (party_type, name) = (arg(&args, "party_type"), arg(&args, "party_name"));
            if !matches!(party_type.as_str(), "Customer" | "Supplier") {
                return Ok(Value::Null);
            }
            require(ctx, &party_type, Perm::Read, &name)?;
            Ok(json!(set_missing::get_payment_terms_template(
                ctx,
                &party_type,
                &name,
                &arg(&args, "company"),
            )?))
        }),
        (PARTY, "get_due_date", |ctx, args| {
            let (party_type, name) = (arg(&args, "party_type"), arg(&args, "party"));
            if !name.is_empty() {
                require(ctx, &party_type, Perm::Read, &name)?;
            }
            let template = arg(&args, "template_name");
            let due = set_missing::get_due_date(
                ctx,
                date_arg(&args, "posting_date"),
                &party_type,
                &name,
                &arg(&args, "company"),
                date_arg(&args, "bill_date"),
                optional(&template),
            )?;
            Ok(json!(due.map(|d| d.to_string())))
        }),
    ];
    for (module, name, handler) in endpoints {
        reg.whitelist(
            &format!("{module}.{name}"),
            Method::new(handler).methods(&["GET", "POST"]),
        );
    }
    reg.whitelist(
        &format!("{PARTY}.get_party_account"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| -> Result<Value> {
            let (party_type, name) = (arg(&args, "party_type"), arg(&args, "party"));
            let account = party::find_party_account(ctx, &party_type, &name, &arg(&args, "company"))?;
            if let Some(account) = &account {
                require(ctx, Account::DOCTYPE, Perm::Read, account)?;
            }
            Ok(json!(account))
        })
        .methods(&["GET", "POST"]),
    );
}
