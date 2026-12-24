//! Script Report Accounts (ACC-07) di atas kerangka `frappe_core::report`.
//!
//! Angka dihitung dengan `f64` seperti Python (kolom desimal dibaca Frappe sebagai `float`), sehingga jumlah dan
//! saldo berjalan sama persis dengan laporan Python.

use std::collections::HashMap;

use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{self, Number, Value};
use frappe_core::num::cint;
use frappe_core::report::Report;
use frappe_core::store::Row;
use frappe_core::{Ctx, Error, Registry, Result};

pub mod bank_clearance_summary;
pub mod bank_reconciliation_statement;
pub mod billing_gap;
pub mod budget_variance;
pub mod consolidated;
pub mod consolidated_trial_balance;
pub mod deferred;
pub mod equity;
pub mod financial_statements;
pub mod general_ledger;
pub mod integrity;
pub mod itemwise;
pub mod ledger;
pub mod party_ledger_summary;
pub mod payment_summary;
pub mod pos_payment;
pub mod profitability;
pub mod receivable;
pub mod registers;
pub mod summary;
pub mod tax;
pub mod trends;
pub mod trial_balance;

pub(crate) const ACCOUNTS_ROLES: &[&str] = &["Accounts User", "Accounts Manager", "Auditor"];

/// Mendaftarkan laporan Accounts.
pub fn register(reg: &mut Registry) {
    for report in [
        Report {
            name: "General Ledger",
            ref_doctype: "GL Entry",
            roles: ACCOUNTS_ROLES,
            add_total_row: false,
            execute: general_ledger::execute,
        },
        Report {
            name: "Trial Balance",
            ref_doctype: "GL Entry",
            roles: &["Accounts User", "Accounts Manager", "Auditor"],
            add_total_row: false,
            execute: trial_balance::execute,
        },
        Report {
            name: "Consolidated Trial Balance",
            ref_doctype: "GL Entry",
            roles: ACCOUNTS_ROLES,
            add_total_row: false,
            execute: consolidated_trial_balance::execute,
        },
        Report {
            name: "Balance Sheet",
            ref_doctype: "GL Entry",
            roles: ACCOUNTS_ROLES,
            add_total_row: false,
            execute: financial_statements::balance_sheet,
        },
        Report {
            name: "Profit and Loss Statement",
            ref_doctype: "GL Entry",
            roles: ACCOUNTS_ROLES,
            add_total_row: false,
            execute: financial_statements::profit_and_loss,
        },
        Report {
            name: "Deferred Revenue and Expense",
            ref_doctype: "GL Entry",
            roles: &["Accounts User", "Accounts Manager", "Auditor"],
            add_total_row: false,
            execute: deferred::execute,
        },
        Report {
            name: "Tax Withholding Details",
            ref_doctype: "Purchase Invoice",
            roles: &["Purchase User", "Accounts Manager", "Accounts User", "Auditor"],
            add_total_row: true,
            execute: tax::tax_withholding_details,
        },
        Report {
            name: "TDS Computation Summary",
            ref_doctype: "Purchase Invoice",
            roles: &["Purchase User", "Accounts Manager", "Accounts User", "Auditor"],
            add_total_row: true,
            execute: tax::tds_computation_summary,
        },
        Report {
            name: "Bank Reconciliation Statement",
            ref_doctype: "Journal Entry",
            roles: ACCOUNTS_ROLES,
            add_total_row: false,
            execute: bank_reconciliation_statement::execute,
        },
        Report {
            name: "Bank Clearance Summary",
            ref_doctype: "Journal Entry",
            roles: ACCOUNTS_ROLES,
            add_total_row: false,
            execute: bank_clearance_summary::execute,
        },
        Report {
            name: "Accounts Receivable",
            ref_doctype: "Sales Invoice",
            roles: &["Accounts User", "Accounts Manager"],
            add_total_row: false,
            execute: receivable::accounts_receivable,
        },
        Report {
            name: "Accounts Payable",
            ref_doctype: "Purchase Invoice",
            roles: &["Accounts User", "Purchase User", "Accounts Manager", "Auditor"],
            add_total_row: false,
            execute: receivable::accounts_payable,
        },
        Report {
            name: "Voucher-wise Balance",
            ref_doctype: "GL Entry",
            roles: ACCOUNTS_ROLES,
            add_total_row: false,
            execute: ledger::voucher_wise_balance,
        },
        Report {
            name: "Day Book",
            ref_doctype: "GL Entry",
            roles: ACCOUNTS_ROLES,
            add_total_row: false,
            execute: ledger::day_book,
        },
        Report {
            name: "Payment Ledger",
            ref_doctype: "Payment Ledger Entry",
            roles: ACCOUNTS_ROLES,
            add_total_row: false,
            execute: ledger::payment_ledger,
        },
        Report {
            name: "Trial Balance for Party",
            ref_doctype: "GL Entry",
            roles: ACCOUNTS_ROLES,
            add_total_row: false,
            execute: ledger::trial_balance_for_party,
        },
        Report {
            name: "Accounts Receivable Summary",
            ref_doctype: "Sales Invoice",
            roles: &["Accounts User", "Accounts Manager"],
            add_total_row: true,
            execute: summary::receivable_summary,
        },
        Report {
            name: "Accounts Payable Summary",
            ref_doctype: "Purchase Invoice",
            roles: &["Accounts User", "Purchase User", "Accounts Manager", "Auditor"],
            add_total_row: true,
            execute: summary::payable_summary,
        },
        Report {
            name: "Customer Ledger Summary",
            ref_doctype: "Sales Invoice",
            roles: &["Accounts Manager", "Accounts User"],
            add_total_row: true,
            execute: party_ledger_summary::customer,
        },
        Report {
            name: "Supplier Ledger Summary",
            ref_doctype: "Purchase Invoice",
            roles: &["Accounts Manager", "Accounts User"],
            add_total_row: true,
            execute: party_ledger_summary::supplier,
        },
        Report {
            name: "POS Register",
            ref_doctype: "POS Invoice",
            roles: &["Accounts Manager", "Accounts User"],
            add_total_row: false,
            execute: pos_payment::pos_register,
        },
        Report {
            name: "Payment Period Based On Invoice Date",
            ref_doctype: "Journal Entry",
            roles: ACCOUNTS_ROLES,
            add_total_row: true,
            execute: pos_payment::payment_period,
        },
        Report {
            name: "Gross and Net Profit Report",
            ref_doctype: "GL Entry",
            roles: ACCOUNTS_ROLES,
            add_total_row: false,
            execute: financial_statements::gross_net::execute,
        },
        Report {
            name: "Profitability Analysis",
            ref_doctype: "GL Entry",
            roles: ACCOUNTS_ROLES,
            add_total_row: false,
            execute: profitability::profitability_analysis,
        },
        Report {
            name: "Dimension-wise Accounts Balance Report",
            ref_doctype: "GL Entry",
            roles: &[],
            add_total_row: false,
            execute: profitability::dimension_balance,
        },
        Report {
            name: "Budget Variance Report",
            ref_doctype: "Cost Center",
            roles: &[
                "Accounts Manager",
                "Auditor",
                "Accounts User",
                "Sales User",
                "Purchase User",
            ],
            add_total_row: false,
            execute: budget_variance::execute,
        },
        Report {
            name: "Cash Flow",
            ref_doctype: "GL Entry",
            roles: ACCOUNTS_ROLES,
            add_total_row: false,
            execute: financial_statements::cash_flow::execute,
        },
        Report {
            name: "Financial Ratios",
            ref_doctype: "Account",
            roles: &["Accounts User", "Auditor", "Accounts Manager"],
            add_total_row: false,
            execute: financial_statements::ratios::execute,
        },
        Report {
            name: "Sales Register",
            ref_doctype: "Sales Invoice",
            roles: &["Accounts Manager", "Accounts User"],
            add_total_row: true,
            execute: registers::sales_register,
        },
        Report {
            name: "Purchase Register",
            ref_doctype: "Purchase Invoice",
            roles: &["Accounts User", "Purchase User", "Accounts Manager", "Auditor"],
            add_total_row: true,
            execute: registers::purchase_register,
        },
        Report {
            name: "Account Balance",
            ref_doctype: "Bank Account",
            roles: &[],
            add_total_row: false,
            execute: summary::account_balance,
        },
        Report {
            name: "Trial Balance (Simple)",
            ref_doctype: "GL Entry",
            roles: ACCOUNTS_ROLES,
            add_total_row: true,
            execute: summary::trial_balance_simple,
        },
        Report {
            name: "Invalid Ledger Entries",
            ref_doctype: "GL Entry",
            roles: &[],
            add_total_row: false,
            execute: integrity::invalid_ledger_entries,
        },
        Report {
            name: "General and Payment Ledger Comparison",
            ref_doctype: "GL Entry",
            roles: ACCOUNTS_ROLES,
            add_total_row: false,
            execute: integrity::ledger_comparison,
        },
        Report {
            name: "Share Ledger",
            ref_doctype: "Share Transfer",
            roles: &["Administrator", "System Manager"],
            add_total_row: false,
            execute: equity::share_ledger,
        },
        Report {
            name: "Share Balance",
            ref_doctype: "Share Transfer",
            roles: &["System Manager"],
            add_total_row: false,
            execute: equity::share_balance,
        },
        Report {
            name: "Sales Partners Commission",
            ref_doctype: "Sales Invoice",
            roles: &["Accounts Manager", "Accounts User"],
            add_total_row: false,
            execute: equity::sales_partners_commission,
        },
        Report {
            name: "Cheques and Deposits Incorrectly cleared",
            ref_doctype: "Payment Entry",
            roles: &["Accounts User", "Accounts Manager"],
            add_total_row: false,
            execute: equity::incorrectly_cleared,
        },
        Report {
            name: "Item-wise Sales Register",
            ref_doctype: "Sales Invoice",
            roles: &["Accounts Manager", "Accounts User"],
            add_total_row: true,
            execute: itemwise::sales_register,
        },
        Report {
            name: "Item-wise Purchase Register",
            ref_doctype: "Purchase Invoice",
            roles: &["Accounts User", "Purchase User", "Accounts Manager", "Auditor"],
            add_total_row: true,
            execute: itemwise::purchase_register,
        },
        Report {
            name: "Delivered Items To Be Billed",
            ref_doctype: "Delivery Note",
            roles: &["Accounts User", "Accounts Manager"],
            add_total_row: false,
            execute: billing_gap::delivered_to_bill,
        },
        Report {
            name: "Received Items To Be Billed",
            ref_doctype: "Purchase Receipt",
            roles: &["Accounts Manager", "Accounts User"],
            add_total_row: false,
            execute: billing_gap::received_to_bill,
        },
        Report {
            name: "Billed Items To Be Received",
            ref_doctype: "Purchase Invoice",
            roles: &["Accounts User", "Accounts Manager"],
            add_total_row: false,
            execute: billing_gap::billed_to_receive,
        },
        Report {
            name: "Inactive Sales Items",
            ref_doctype: "Sales Invoice",
            roles: &["Accounts Manager", "Accounts User"],
            add_total_row: false,
            execute: billing_gap::inactive_sales_items,
        },
        Report {
            name: "Consolidated Accounts Receivable",
            ref_doctype: "Sales Invoice",
            roles: ACCOUNTS_ROLES,
            add_total_row: false,
            execute: consolidated::consolidated_receivable,
        },
        Report {
            name: "Consolidated Accounts Payable",
            ref_doctype: "Purchase Invoice",
            roles: ACCOUNTS_ROLES,
            add_total_row: false,
            execute: consolidated::consolidated_payable,
        },
        Report {
            name: "Consolidated Accounts Receivable Summary",
            ref_doctype: "Sales Invoice",
            roles: ACCOUNTS_ROLES,
            add_total_row: false,
            execute: consolidated::consolidated_receivable_summary,
        },
        Report {
            name: "Consolidated Accounts Payable Summary",
            ref_doctype: "Purchase Invoice",
            roles: ACCOUNTS_ROLES,
            add_total_row: false,
            execute: consolidated::consolidated_payable_summary,
        },
        Report {
            name: "Sales Payment Summary",
            ref_doctype: "Sales Invoice",
            roles: &["Accounts Manager", "Accounts User"],
            add_total_row: false,
            execute: payment_summary::execute,
        },
        Report {
            name: "Sales Invoice Trends",
            ref_doctype: "Sales Invoice",
            roles: &["Accounts User", "Accounts Manager"],
            add_total_row: false,
            execute: trends::sales_invoice_trends,
        },
        Report {
            name: "Purchase Invoice Trends",
            ref_doctype: "Purchase Invoice",
            roles: &["Accounts User", "Purchase User", "Accounts Manager", "Auditor"],
            add_total_row: false,
            execute: trends::purchase_invoice_trends,
        },
    ] {
        reg.report(report);
    }
}

pub(crate) fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

/// Nilai filter sebagai teks (`""` bila kosong).
pub(crate) fn get<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Filter centang (`cint`).
pub(crate) fn on(row: &Row, key: &str) -> bool {
    row.get(key).is_some_and(|v| cint(v, 0) != 0)
}

/// `frappe.parse_json` untuk filter daftar: array JSON, teks JSON, atau teks dipisah koma.
pub(crate) fn list(row: &Row, key: &str) -> Vec<String> {
    match row.get(key) {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        Some(Value::String(s)) if s.trim_start().starts_with('[') => {
            serde_json::from_str::<Vec<String>>(s).unwrap_or_default()
        }
        Some(Value::String(s)) => s
            .split(',')
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

/// Tanggal filter atau baris (`YYYY-MM-DD`, boleh diikuti waktu).
pub(crate) fn date(row: &Row, key: &str) -> Option<NaiveDate> {
    let text = get(row, key);
    NaiveDate::parse_from_str(text.get(..10).unwrap_or(text), "%Y-%m-%d").ok()
}

/// Angka baris (`flt` tanpa pembulatan).
pub(crate) fn num(row: &Row, key: &str) -> f64 {
    match row.get(key) {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0.0),
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        _ => 0.0,
    }
}

/// `f64` ke JSON.
pub(crate) fn number(value: f64) -> Value {
    Number::from_f64(value).map_or(Value::from(0), Value::Number)
}

/// Pohon (`lft`, `rgt`) DocType: nama turunan (termasuk dirinya) dari `names`.
pub(crate) fn with_children(ctx: &mut Ctx<'_>, doctype: &str, names: &[String]) -> Result<Vec<String>> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let rows = ctx.store.find(doctype, &[])?;
    let bound = |r: &Row, k: &str| r.get(k).map_or(0, |v| cint(v, 0));
    let ranges: Vec<(i64, i64)> = rows
        .iter()
        .filter(|r| names.iter().any(|n| n == get(r, "name")))
        .map(|r| (bound(r, "lft"), bound(r, "rgt")))
        .collect();
    let mut out: Vec<String> = rows
        .iter()
        .filter(|r| {
            ranges
                .iter()
                .any(|(l, g)| bound(r, "lft") >= *l && bound(r, "rgt") <= *g)
        })
        .map(|r| get(r, "name").to_string())
        .collect();
    // Node tanpa lft/rgt (data tidak lengkap) tetap dipakai apa adanya.
    for name in names {
        if !out.contains(name) {
            out.push(name.clone());
        }
    }
    Ok(out)
}

/// Nilai `name -> field` satu DocType.
pub(crate) fn name_map(ctx: &mut Ctx<'_>, doctype: &str, field: &str) -> Result<HashMap<String, String>> {
    if !ctx.registry.has(doctype) {
        return Ok(HashMap::new());
    }
    Ok(ctx
        .store
        .find(doctype, &[])?
        .iter()
        .map(|r| (get(r, "name").to_string(), text(r.get(field))))
        .collect())
}

/// Nilai sel sebagai teks; angka ditulis apa adanya (`1`, `0.5`).
pub(crate) fn text(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => u8::from(*b).to_string(),
        Some(other) => other.to_string(),
    }
}

/// Mata uang Company.
pub(crate) fn company_currency(ctx: &mut Ctx<'_>, company: &str) -> Result<String> {
    Ok(frappe_core::store::get(ctx.store, "Company", company)?
        .map(|r| get(&r, "default_currency").to_string())
        .unwrap_or_default())
}

/// `validate_date_range`.
pub(crate) fn validate_date_range(filters: &Row) -> Result<()> {
    if let (Some(from), Some(to)) = (date(filters, "from_date"), date(filters, "to_date")) {
        if from > to {
            return throw("From Date must be before To Date");
        }
    }
    Ok(())
}
