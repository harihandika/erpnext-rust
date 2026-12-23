//! `costing/budgets.py` (PRJ-04-007): aturan Budget dan status akun terhadapnya.

use std::collections::BTreeMap;

use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::store::Row;

use super::float;
use crate::util::{dec, int, text};

/// `(tahap, field berlaku, aksi tahunan, aksi bulanan)`.
pub const CONTROL_STAGES: [(&str, &str, &str, &str); 4] = [
    (
        "Purchase Order",
        "applicable_on_purchase_order",
        "action_if_annual_budget_exceeded_on_po",
        "action_if_accumulated_monthly_budget_exceeded_on_po",
    ),
    (
        "Material Request",
        "applicable_on_material_request",
        "action_if_annual_budget_exceeded_on_mr",
        "action_if_accumulated_monthly_budget_exceeded_on_mr",
    ),
    (
        "Expense",
        "applicable_on_booking_actual_expenses",
        "action_if_annual_budget_exceeded",
        "action_if_accumulated_monthly_budget_exceeded",
    ),
    (
        "Cumulative",
        "applicable_on_cumulative_expense",
        "action_if_annual_exceeded_on_cumulative_expense",
        "action_if_accumulated_monthly_exceeded_on_cumulative_expense",
    ),
];

/// Field Budget yang dibaca tab Costing dan Budgets.
pub fn budget_fields() -> Vec<&'static str> {
    let mut fields = vec![
        "name",
        "account",
        "budget_amount",
        "budget_start_date",
        "budget_end_date",
    ];
    for (_, applies, annual, monthly) in CONTROL_STAGES {
        fields.extend([applies, annual, monthly]);
    }
    fields
}

/// Nilai akun yang dibandingkan dengan budget.
#[derive(Debug, Default, Clone, Copy)]
pub struct Spend {
    /// Realisasi tahun fiskal berjalan.
    pub actual: f64,
    /// Order yang belum ditagih.
    pub ordered: f64,
    /// Permintaan yang belum dipesan.
    pub requested: f64,
    /// Realisasi sepanjang periode budget.
    pub spent: f64,
    /// Realisasi periode budget sampai akhir bulan ini.
    pub spent_to_date: f64,
}

/// Jumlah distribusi budget per bulan `YYYY-MM`.
pub type ByMonth = BTreeMap<String, f64>;

/// `(tahap, periode, aksi)` untuk tiap tahap yang dicek budget.
fn stage_actions(budget: &Row) -> Vec<(&'static str, &'static str, String)> {
    let mut out = Vec::new();
    for (stage, applies, annual, monthly) in CONTROL_STAGES {
        if int(budget, applies) != 0 {
            out.push((stage, "annual", text(budget, annual).to_string()));
            out.push((stage, "monthly", text(budget, monthly).to_string()));
        }
    }
    out
}

/// Aturan terkuat budget `(tahap, aksi)`: Stop sebelum Warn; `None` bila hanya mencatat.
pub fn budget_control(budget: &Row) -> Option<(&'static str, &'static str)> {
    let actions = stage_actions(budget);
    ["Stop", "Warn"].into_iter().find_map(|wanted| {
        actions
            .iter()
            .find(|(_, _, action)| action == wanted)
            .map(|(stage, _, _)| (*stage, wanted))
    })
}

/// Label aturan, mis. "Stops on orders".
pub fn rule_label(control: Option<(&str, &str)>) -> String {
    let Some((stage, action)) = control else {
        return "Tracks only".to_string();
    };
    let verb = if action == "Stop" { "Stops" } else { "Warns" };
    let object = match stage {
        "Purchase Order" => "orders",
        "Material Request" => "requests",
        "Expense" => "expenses",
        _ => "total spend",
    };
    format!("{verb} on {object}")
}

/// Distribusi budget terakumulasi sampai bulan `today`.
pub fn monthly_budget_to_date(by_month: &ByMonth, today: NaiveDate) -> f64 {
    let this_month = today.format("%Y-%m").to_string();
    by_month
        .iter()
        .filter(|(month, _)| **month <= this_month)
        .map(|(_, amount)| amount)
        .sum()
}

/// Status akun: none, blocked, over, over_to_date, atau ok.
pub fn account_status(budget: Option<(&Row, &ByMonth)>, spend: &Spend, today: NaiveDate) -> &'static str {
    let Some((budget, by_month)) = budget else {
        return "none";
    };
    let annual_limit = float(dec(budget, "budget_amount"));
    let monthly_limit = monthly_budget_to_date(by_month, today);
    let exceeded: Vec<(&str, String)> = stage_actions(budget)
        .into_iter()
        .filter(|(stage, period, _)| {
            let amount = match *stage {
                "Purchase Order" => spend.ordered,
                "Material Request" => spend.requested,
                "Cumulative" => spend.ordered + spend.requested + spend.actual,
                _ if *period == "annual" => spend.spent,
                _ => spend.spent_to_date,
            };
            let limit = if *period == "annual" {
                annual_limit
            } else {
                monthly_limit
            };
            ((amount - limit) * 100.0).round() > 0.0
        })
        .map(|(_, period, action)| (period, action))
        .collect();
    if exceeded.iter().any(|(_, action)| action == "Stop") {
        "blocked"
    } else if exceeded.iter().any(|(period, _)| *period == "annual") {
        "over"
    } else if exceeded.is_empty() {
        "ok"
    } else {
        "over_to_date"
    }
}

/// `budget_summary` untuk baris akun.
pub fn budget_summary(budget: &Row, spend: &Spend) -> Value {
    let control = budget_control(budget);
    let amount = float(dec(budget, "budget_amount"));
    json!({
        "amount": amount,
        "control": control.map(|(stage, action)| json!({"stage": stage, "action": action})),
        "rule": rule_label(control),
        "spent": spend.spent,
        "available": amount - spend.spent - spend.ordered - spend.requested,
    })
}
