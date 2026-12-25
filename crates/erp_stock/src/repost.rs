//! Repost voucher yang nilai stoknya berubah karena entri mundur atau pembatalan (`repost_gl_entries`): rate
//! baris diperbarui, lalu General Ledger voucher itu dihapus dan dibuat ulang, seperti Python.
//!
//! Didukung: Stock Entry (Material Receipt, Issue, Transfer), Purchase Receipt, Delivery Note, dan Stock
//! Reconciliation. Rate gudang tujuan sebuah transfer sudah diperbarui oleh Stock Ledger. Voucher lain (mis.
//! Sales/Purchase Invoice) belum, jadi seluruh transaksi ditolak.

use erp_accounts_core::general_ledger::PostingOptions;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::{Ctx, Result, document};

use crate::budget::make_gl_entries;
use crate::common::{flag, row_of, s, text, throw};
use crate::{DeliveryNote, PurchaseReceipt, StockEntry, StockReconciliation, purchase_receipt_gl};

fn delete_gl(ctx: &mut Ctx<'_>, voucher_type: &str, voucher_no: &str) -> Result<()> {
    ctx.store.delete(
        "GL Entry",
        &[
            ("voucher_type", Value::from(voucher_type)),
            ("voucher_no", Value::from(voucher_no)),
            ("is_cancelled", Value::from(0)),
        ],
    )?;
    Ok(())
}

pub(crate) fn repost(ctx: &mut Ctx<'_>, revalued: &[(String, String)]) -> Result<()> {
    for (voucher_type, name) in revalued {
        match voucher_type.as_str() {
            "Stock Reconciliation" => {
                let doc: StockReconciliation = document::get(ctx, name)?;
                delete_gl(ctx, voucher_type, name)?;
                doc.post_gl(ctx)?;
            }
            "Stock Entry"
                if matches!(
                    text(&row_of(ctx, voucher_type, name)?, "purpose"),
                    "Material Receipt" | "Material Issue" | "Material Transfer"
                ) =>
            {
                let mut doc: StockEntry = document::get(ctx, name)?;
                doc.apply_outgoing_rates(ctx)?;
                delete_gl(ctx, voucher_type, name)?;
                doc.post_gl(ctx)?;
            }
            "Purchase Receipt" => {
                let doc: PurchaseReceipt = document::get(ctx, name)?;
                delete_gl(ctx, voucher_type, name)?;
                if flag(
                    &row_of(ctx, "Company", s(&doc.company))?,
                    "enable_perpetual_inventory",
                ) {
                    let gl_map = purchase_receipt_gl::compose(ctx, &serde_json::to_value(&doc)?)?;
                    make_gl_entries(ctx, gl_map, PostingOptions::default())?;
                }
            }
            "Delivery Note" => {
                let mut doc: DeliveryNote = document::get(ctx, name)?;
                doc.apply_outgoing_rates(ctx)?;
                delete_gl(ctx, voucher_type, name)?;
                doc.post_gl(ctx)?;
            }
            _ => {
                return throw(format!(
                    "This entry changes the stock value of {voucher_type} {name}, and reposting it is not supported yet"
                ));
            }
        }
    }
    Ok(())
}
