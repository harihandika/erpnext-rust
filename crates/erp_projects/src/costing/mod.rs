//! Costing proyek (PRJ-04), port `projects/doctype/project/costing/`: query biaya dan tagihan, ringkasan tab
//! Costing, billing, sumber biaya, budget, dan akun.
//!
//! DocType modul lain (Sales Invoice, Purchase Invoice, Stock Ledger Entry, Budget, GL Entry, ...) dibaca bila
//! terdaftar; yang tidak terdaftar bernilai nol.

pub mod accounts;
pub mod billing;
pub mod budgets;
pub mod drivers;
pub mod project_budgets;
pub mod summary;

use std::collections::{BTreeMap, BTreeSet};

use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::rust_decimal::prelude::ToPrimitive;
use frappe_core::meta::serde_json::Value;
use frappe_core::permissions::{self, Perm};
use frappe_core::query::{self, ListQuery};
use frappe_core::store::Row;
use frappe_core::{Ctx, Error, Result};

use crate::util::{dec, find, get_row, int, text};

/// Jenis voucher stok yang dihitung sebagai pemakaian.
pub const CONSUMPTION_VOUCHER_TYPES: [&str; 3] = ["Stock Entry", "Delivery Note", "Sales Invoice"];
const VALUATION_ACCOUNT_TYPE: &str = "Expenses Included In Valuation";

/// Jumlah per bulan `YYYY-MM`.
pub type Months = BTreeMap<String, Decimal>;

/// Total semua bulan.
pub fn total(months: &Months) -> Decimal {
    months.values().copied().sum()
}

/// Angka untuk payload JSON.
pub(crate) fn float(value: Decimal) -> f64 {
    value.to_f64().unwrap_or(0.0)
}

fn add_month(months: &mut Months, date: &str, amount: Decimal) {
    let key = date.get(..7).unwrap_or("").to_string();
    *months.entry(key).or_default() += amount;
}

/// Gabungkan `second` ke `first`.
pub(crate) fn combine(mut first: Months, second: Months) -> Months {
    for (key, amount) in second {
        *first.entry(key).or_default() += amount;
    }
    first
}

/// Nama dokumen `doctype` yang boleh dibaca pengguna.
pub(crate) fn readable_names(ctx: &mut Ctx<'_>, doctype: &str) -> Result<BTreeSet<String>> {
    if !ctx.registry.has(doctype) || !can(ctx, doctype, Perm::Read)? {
        return Ok(BTreeSet::new());
    }
    Ok(query::get_list(ctx, doctype, &ListQuery::default())?
        .iter()
        .map(|r| text(r, "name").to_string())
        .collect())
}

/// `frappe.has_permission(doctype, ptype)`; DocType yang tidak terdaftar dianggap tidak boleh.
pub(crate) fn can(ctx: &mut Ctx<'_>, doctype: &str, ptype: Perm) -> Result<bool> {
    if !ctx.registry.has(doctype) {
        return Ok(false);
    }
    permissions::has_permission(ctx, doctype, ptype, None)
}

/// `check_access`: baca Project.
pub fn check_access(ctx: &mut Ctx<'_>, project: &str) -> Result<Row> {
    let row =
        get_row(ctx, "Project", project)?.ok_or_else(|| Error::not_found("Project", project.to_string()))?;
    if !permissions::has_permission(ctx, "Project", Perm::Read, Some(&row))? {
        return Err(Error::PermissionDenied("Not permitted".into()));
    }
    Ok(row)
}

/// Baris anak beserta induknya.
pub type Pairs = Vec<(Row, Row)>;

/// `ProjectCostQueries`: biaya dan tagihan satu proyek dari dokumen yang dibukukan kepadanya.
#[derive(Debug, Clone)]
pub struct ProjectCostQueries {
    project: String,
    readable_only: bool,
}

impl ProjectCostQueries {
    /// Total dari semua dokumen.
    pub fn new(project: &str) -> Self {
        ProjectCostQueries {
            project: project.to_string(),
            readable_only: false,
        }
    }

    /// Hanya dokumen yang boleh dibaca pengguna.
    pub fn readable(project: &str) -> Self {
        ProjectCostQueries {
            project: project.to_string(),
            readable_only: true,
        }
    }

    fn rows(&self, ctx: &mut Ctx<'_>, doctype: &str, extra: &[(&str, Value)]) -> Result<Vec<Row>> {
        if self.project.is_empty() {
            return Ok(Vec::new());
        }
        let mut filters = vec![("project", Value::from(self.project.as_str()))];
        filters.extend_from_slice(extra);
        find(ctx, doctype, &filters)
    }

    fn keep(&self, ctx: &mut Ctx<'_>, doctype: &str, rows: Vec<Row>, key: &str) -> Result<Vec<Row>> {
        if !self.readable_only {
            return Ok(rows);
        }
        let allowed = readable_names(ctx, doctype)?;
        Ok(rows
            .into_iter()
            .filter(|r| allowed.contains(text(r, key)))
            .collect())
    }

    /// Baris anak tersubmit untuk proyek: yang proyeknya kosong mengikuti induk (pasangan pertama), dan yang
    /// menyebut proyek sendiri (pasangan kedua).
    pub fn item_rows(&self, ctx: &mut Ctx<'_>, parent: &str, child: &str) -> Result<(Pairs, Pairs)> {
        let mut inherited = Vec::new();
        for doc in self.rows(ctx, parent, &[("docstatus", Value::from(1))])? {
            let items = find(
                ctx,
                child,
                &[
                    ("parent", Value::from(text(&doc, "name"))),
                    ("parenttype", Value::from(parent)),
                ],
            )?;
            for item in items {
                if text(&item, "project").is_empty() {
                    inherited.push((doc.clone(), item));
                }
            }
        }
        let mut own = Vec::new();
        for item in self.rows(ctx, child, &[("docstatus", Value::from(1))])? {
            if text(&item, "parenttype") != parent {
                continue;
            }
            if let Some(doc) = get_row(ctx, parent, text(&item, "parent"))? {
                own.push((doc, item));
            }
        }
        Ok((inherited, own))
    }

    /// Log waktu tersubmit proyek.
    pub fn time_logs(&self, ctx: &mut Ctx<'_>) -> Result<Vec<Row>> {
        let rows = self.rows(ctx, "Timesheet Detail", &[("docstatus", Value::from(1))])?;
        self.keep(ctx, "Timesheet", rows, "parent")
    }

    fn time_log_months(&self, ctx: &mut Ctx<'_>, field: &str) -> Result<Months> {
        let mut months = Months::new();
        for log in self.time_logs(ctx)? {
            // Hari kerja mulai, atau selesai bila tidak ada waktu mulai.
            let date = match text(&log, "from_time") {
                "" => text(&log, "to_time"),
                from => from,
            };
            add_month(&mut months, date, dec(&log, field));
        }
        Ok(months)
    }

    /// Biaya tenaga kerja.
    pub fn labour_cost(&self, ctx: &mut Ctx<'_>) -> Result<Months> {
        self.time_log_months(ctx, "base_costing_amount")
    }

    /// Jam kerja.
    pub fn labour_hours(&self, ctx: &mut Ctx<'_>) -> Result<Months> {
        self.time_log_months(ctx, "hours")
    }

    /// Bagian baris lain yang tetap biaya setelah klaim landed cost faktur.
    fn expensed_share(&self, ctx: &mut Ctx<'_>, invoice: &Row) -> Result<Decimal> {
        let claimed = dec(invoice, "claimed_landed_cost_amount");
        if claimed <= Decimal::ZERO {
            return Ok(Decimal::ONE);
        }
        let mut valuation = Decimal::ZERO;
        for item in find(
            ctx,
            "Purchase Invoice Item",
            &[("parent", Value::from(text(invoice, "name")))],
        )? {
            if account_type(ctx, text(&item, "expense_account"))? == VALUATION_ACCOUNT_TYPE {
                valuation += dec(&item, "base_net_amount");
            }
        }
        if claimed <= valuation {
            return Ok(Decimal::ONE);
        }
        let net = dec(invoice, "base_net_total");
        Ok((net - claimed)
            .checked_div(net - valuation)
            .unwrap_or(Decimal::ZERO))
    }

    /// Pembelian non-stok dan drop ship di luar subkontrak dan valuasi stok: `(faktur, item, jumlah)`.
    pub fn non_stock_purchases(&self, ctx: &mut Ctx<'_>) -> Result<Vec<(Row, Row, Decimal)>> {
        let (inherited, own) = self.item_rows(ctx, "Purchase Invoice", "Purchase Invoice Item")?;
        let allowed = if self.readable_only {
            Some(readable_names(ctx, "Purchase Invoice")?)
        } else {
            None
        };
        let mut out = Vec::new();
        for (invoice, item) in inherited.into_iter().chain(own) {
            if allowed
                .as_ref()
                .is_some_and(|a| !a.contains(text(&invoice, "name")))
            {
                continue;
            }
            let stocked = get_row(ctx, "Item", text(&item, "item_code"))?
                .is_some_and(|r| int(&r, "is_stock_item") != 0);
            if stocked && int(&item, "delivered_by_supplier") != 1 {
                continue;
            }
            let subcontracted = get_row(ctx, "Purchase Order", text(&item, "purchase_order"))?
                .is_some_and(|r| int(&r, "is_subcontracted") != 0);
            if subcontracted || account_type(ctx, text(&item, "expense_account"))? == VALUATION_ACCOUNT_TYPE {
                continue;
            }
            // Retur mengikuti klaim landed cost faktur yang diretur.
            let against = text(&invoice, "return_against").to_string();
            let claimed_invoice = if against.is_empty() {
                invoice.clone()
            } else {
                match get_row(ctx, "Purchase Invoice", &against)? {
                    Some(row) => row,
                    None => continue,
                }
            };
            let claimed = dec(&claimed_invoice, "claimed_landed_cost_amount");
            if claimed > Decimal::ZERO && claimed >= dec(&claimed_invoice, "base_net_total") {
                continue;
            }
            let share = self.expensed_share(ctx, &claimed_invoice)?;
            let amount = dec(&item, "base_net_amount") * share;
            out.push((invoice, item, amount));
        }
        Ok(out)
    }

    /// Biaya pembelian yang langsung dibebankan.
    pub fn purchase_cost(&self, ctx: &mut Ctx<'_>) -> Result<Months> {
        let mut months = Months::new();
        for (invoice, _, amount) in self.non_stock_purchases(ctx)? {
            add_month(&mut months, text(&invoice, "posting_date"), amount);
        }
        Ok(months)
    }

    /// Entri ledger saat stok keluar untuk proyek (penerimaan tidak dihitung).
    pub fn stock_consumption_entries(&self, ctx: &mut Ctx<'_>) -> Result<Vec<Row>> {
        let rows = self.rows(ctx, "Stock Ledger Entry", &[("is_cancelled", Value::from(0))])?;
        let mut out = Vec::new();
        for row in rows {
            let voucher = text(&row, "voucher_type");
            if !CONSUMPTION_VOUCHER_TYPES.contains(&voucher) {
                continue;
            }
            if voucher == "Stock Entry" {
                let receipt = get_row(ctx, "Stock Entry", text(&row, "voucher_no"))?
                    .is_some_and(|r| text(&r, "purpose") == "Material Receipt");
                if receipt {
                    continue;
                }
            }
            out.push(row);
        }
        self.keep(ctx, "Stock Ledger Entry", out, "name")
    }

    /// Stok terpakai ditambah biaya yang dikapitalisasi pada stock entry proyek.
    pub fn material_cost(&self, ctx: &mut Ctx<'_>) -> Result<Months> {
        let mut consumed = Months::new();
        for entry in self.stock_consumption_entries(ctx)? {
            add_month(
                &mut consumed,
                text(&entry, "posting_date"),
                -dec(&entry, "stock_value_difference"),
            );
        }
        let mut capitalised = Months::new();
        for row in self.rows(ctx, "Stock Entry Detail", &[])? {
            let Some(entry) = get_row(ctx, "Stock Entry", text(&row, "parent"))? else {
                continue;
            };
            if int(&entry, "docstatus") != 1 || text(&entry, "purpose") == "Material Receipt" {
                continue;
            }
            add_month(
                &mut capitalised,
                text(&entry, "posting_date"),
                dec(&row, "additional_cost") + dec(&row, "landed_cost_voucher_amount"),
            );
        }
        Ok(combine(consumed, capitalised))
    }

    /// Nilai bersih item Sales Invoice tersubmit untuk proyek, termasuk retur.
    pub fn billed_amount(&self, ctx: &mut Ctx<'_>) -> Result<Months> {
        let (inherited, own) = self.item_rows(ctx, "Sales Invoice", "Sales Invoice Item")?;
        let mut months = Months::new();
        for (invoice, item) in inherited.iter().chain(&own) {
            add_month(
                &mut months,
                text(invoice, "posting_date"),
                dec(item, "base_net_amount"),
            );
        }
        Ok(months)
    }

    /// Klaim biaya (HRMS); kosong bila DocType-nya tidak ada.
    pub fn expense_claim_cost(&self, ctx: &mut Ctx<'_>) -> Result<Months> {
        let mut months = Months::new();
        for row in find(ctx, "Expense Claim Detail", &[])? {
            let Some(claim) = get_row(ctx, "Expense Claim", text(&row, "parent"))? else {
                continue;
            };
            let project = match text(&row, "project") {
                "" => text(&claim, "project"),
                own => own,
            };
            if int(&claim, "docstatus") == 1 && project == self.project {
                add_month(
                    &mut months,
                    text(&claim, "posting_date"),
                    dec(&row, "sanctioned_amount"),
                );
            }
        }
        Ok(months)
    }

    /// Nilai bersih item Sales Order tersubmit untuk proyek.
    pub fn sales_order_amount(&self, ctx: &mut Ctx<'_>) -> Result<Decimal> {
        let (inherited, own) = self.item_rows(ctx, "Sales Order", "Sales Order Item")?;
        Ok(inherited
            .iter()
            .chain(&own)
            .map(|(_, item)| dec(item, "base_net_amount"))
            .sum())
    }
}

fn account_type(ctx: &mut Ctx<'_>, account: &str) -> Result<String> {
    Ok(get_row(ctx, "Account", account)?
        .map(|r| text(&r, "account_type").to_string())
        .unwrap_or_default())
}
