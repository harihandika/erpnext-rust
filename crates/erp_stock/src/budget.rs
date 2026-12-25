//! Cek anggaran saat dokumen stok memposting GL (`general_ledger.make_gl_entries`): `BudgetValidation(gl_map)`
//! (`erp_transactions::budget_controller`) sebelum GL Entry dibuat. Seperti Python, cek ini juga berjalan saat GL
//! voucher dibuat ulang oleh repost (`from_repost` tidak melewatinya).
//!
//! Beda dari Python: pengendali anggaran lama (`validate_expense_against_budget` di `make_entry`) ada di
//! `erp_accounts`, yang bukan dependensi crate ini. Bila Accounts Settings memilihnya, GL dokumen stok tidak
//! diperiksa.

use erp_accounts_core::general_ledger::{self, Posting, PostingOptions};
use erp_transactions::budget_controller;
use erp_transactions::stock_gl::{self, GlOptions, InventoryAccounts};
use erp_transactions::value::{self, setting_flag};
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::{Ctx, Error, Result};

/// `BudgetValidation(gl_map)`, kecuali Accounts Settings memilih pengendali anggaran lama.
fn validate_gl_map(ctx: &mut Ctx<'_>, gl_map: &[Posting]) -> Result<()> {
    if gl_map.is_empty() || setting_flag(ctx, "Accounts Settings", "use_legacy_budget_controller")? {
        return Ok(());
    }
    let mut rows = Vec::with_capacity(gl_map.len());
    for posting in gl_map {
        rows.push(serde_json::to_value(&posting.entry)?);
    }
    budget_controller::validate_gl_map(ctx, &rows)
}

/// `make_gl_entries` dengan cek anggaran lebih dulu.
pub(crate) fn make_gl_entries(
    ctx: &mut Ctx<'_>,
    gl_map: Vec<Posting>,
    options: PostingOptions,
) -> Result<()> {
    validate_gl_map(ctx, &gl_map)?;
    general_ledger::make_gl_entries(ctx, gl_map, options)
}

/// `StockController.make_gl_entries` (`stock_gl::make_gl_entries`) dengan cek anggaran sebelum posting: GL saat
/// submit, pembalikan saat cancel. Hanya untuk company dengan perpetual inventory (atau akuntansi provisional dan
/// aset).
pub(crate) fn make_stock_gl_entries(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &Value,
    options: &GlOptions,
) -> Result<()> {
    let docstatus = value::int(doc, "docstatus");
    if docstatus == 2 {
        let name = value::text(doc, "name").to_string();
        return general_ledger::reverse_gl_entries(ctx, doctype, &name, PostingOptions::default());
    }
    let company_name = value::text(doc, "company").to_string();
    let company = value::record(ctx, "Company", &company_name)?
        .ok_or_else(|| Error::not_found("Company", company_name.as_str()))?;
    let asset = value::rows(doc, "items")
        .iter()
        .any(|r| value::flag(r, "is_fixed_asset"));
    let mut has_stock = !value::rows(doc, "packed_items").is_empty();
    for row in value::rows(doc, "items") {
        if has_stock {
            break;
        }
        has_stock = value::record(ctx, "Item", value::text(row, "item_code"))?
            .is_some_and(|item| value::flag(&item, "is_stock_item"));
    }
    let perpetual = has_stock && value::flag(&company, "enable_perpetual_inventory");
    let accounts = if perpetual {
        stock_gl::get_inventory_account_map(ctx, doc)?
    } else {
        InventoryAccounts::new()
    };
    let provisional = value::flag(&company, "enable_provisional_accounting_for_non_stock_items");
    if docstatus == 1 && (perpetual || provisional || asset) {
        let gl_map = stock_gl::get_gl_entries(ctx, doctype, doc, accounts, options)?;
        make_gl_entries(ctx, gl_map, PostingOptions::default())?;
    }
    Ok(())
}
