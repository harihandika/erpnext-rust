//! Evaluasi Bank Transaction Rule (ACC-08-001): tandai transaksi belum direkonsiliasi dengan aturan pertama
//! (urut prioritas) yang cocok. Port `_run_rule_evaluation`; aturan regex belum didukung (ditolak saat simpan).

use frappe_core::meta::serde_json::Value;
use frappe_core::method::Method;
use frappe_core::scheduler::Frequency;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Perm, Registry, Result, single};

use crate::common::{flag, float, require, text};

const RULE: &str = "Bank Transaction Rule";

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)))
}

fn matches(rule: &Row, conditions: &[Row], transaction: &Row) -> bool {
    if text(rule, "company") != text(transaction, "company") {
        return false;
    }
    let (withdrawal, deposit) = (num(transaction, "withdrawal"), num(transaction, "deposit"));
    match text(rule, "transaction_type") {
        "Withdrawal" if withdrawal == 0.0 => return false,
        "Deposit" if deposit == 0.0 => return false,
        _ => {}
    }
    let amount = if withdrawal != 0.0 { withdrawal } else { deposit };
    let (minimum, maximum) = (num(rule, "min_amount"), num(rule, "max_amount"));
    if (minimum != 0.0 && amount < minimum) || (maximum != 0.0 && amount > maximum) {
        return false;
    }
    let description = text(transaction, "description").to_lowercase();
    conditions.iter().any(|c| {
        let value = text(c, "value").to_lowercase();
        match text(c, "check") {
            "Contains" => description.contains(&value),
            "Starts With" => description.starts_with(&value),
            "Ends With" => description.ends_with(&value),
            _ => false,
        }
    })
}

/// `force`: nilai juga transaksi yang sudah pernah dievaluasi.
pub fn run_rule_evaluation(ctx: &mut Ctx<'_>, force: bool) -> Result<()> {
    if !ctx.registry.has(RULE) || !ctx.registry.has("Bank Transaction") {
        return Ok(());
    }
    let mut rules = ctx.store.find(RULE, &[])?;
    rules.sort_by_key(|r| r.get("priority").map_or(0, |v| frappe_core::num::cint(v, 0)));
    if rules.is_empty() {
        return Ok(());
    }
    let mut conditions = Vec::new();
    for rule in &rules {
        let filters = [("parent", Value::from(text(rule, "name")))];
        conditions.push(
            ctx.store
                .find("Bank Transaction Rule Description Conditions", &filters)?,
        );
    }
    let filters = [
        ("status", Value::from("Unreconciled")),
        ("docstatus", Value::from(1)),
    ];
    for transaction in ctx.store.find("Bank Transaction", &filters)? {
        if !force && flag(&transaction, "is_rule_evaluated") {
            continue;
        }
        let matched = rules
            .iter()
            .zip(&conditions)
            .find(|(rule, conditions)| matches(rule, conditions, &transaction))
            .map(|(rule, _)| text(rule, "name").to_string());
        let values = [
            ("is_rule_evaluated", Value::from(1)),
            (
                "matched_transaction_rule",
                matched.map_or(Value::Null, Value::from),
            ),
        ];
        store::set_value(ctx.store, "Bank Transaction", text(&transaction, "name"), &values)?;
    }
    Ok(())
}

fn scheduled(ctx: &mut Ctx<'_>) -> Result<()> {
    if !ctx.registry.has("Accounts Settings") {
        return Ok(());
    }
    let enabled = single::get_value(
        ctx,
        "Accounts Settings",
        "automatically_run_rules_on_unreconciled_transactions",
    )?;
    if frappe_core::num::cint(&enabled, 0) == 0 {
        return Ok(());
    }
    run_rule_evaluation(ctx, false)
}

pub fn register(reg: &mut Registry) {
    const PATH: &str = "erpnext.accounts.doctype.bank_transaction_rule.bank_transaction_rule";
    reg.whitelist(
        &format!("{PATH}.run_rule_evaluation"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            require(ctx, "Bank Transaction", Perm::Write, "")?;
            run_rule_evaluation(ctx, flag(&args, "force_evaluate"))?;
            Ok(Value::Null)
        })
        .methods(&["POST"]),
    );
    reg.scheduler_event(
        Frequency::HourlyMaintenance,
        "erpnext.accounts.doctype.bank_transaction_rule.bank_transaction_rule.scheduler_run_rule_evaluation",
        scheduled,
    );
}
