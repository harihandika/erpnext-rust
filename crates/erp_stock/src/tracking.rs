//! Serial and Batch Bundle untuk baris voucher stok: dibuat atau dikaitkan sebelum Stock Ledger ditulis
//! (bagian `SerialBatchBundle.make_serial_batch_no_bundle` di `ledger_posting.py`).

use std::collections::HashMap;

use erp_stock_core::StockLedgerEntry;
use erp_stock_core::batch::serial_nos;
use erp_stock_core::bundle::{self, Request};
use erp_stock_core::ledger::posting_datetime;
use frappe_core::meta::serde_json::Value;
use frappe_core::store;
use frappe_core::{Ctx, Result};

use crate::common::{float, row_of, s, text};

/// Isi `serial_and_batch_bundle` setiap entri item serial/batch. `copy_from` memetakan baris voucher ke bundle
/// keluar yang isinya disalin untuk entri masuknya (transfer antar gudang). Mengembalikan bundle per baris.
pub(crate) fn attach_bundles(
    ctx: &mut Ctx<'_>,
    child_doctype: &str,
    entries: &mut [StockLedgerEntry],
    copy_from: &HashMap<String, String>,
) -> Result<HashMap<String, String>> {
    let mut bundles = HashMap::new();
    for sle in entries.iter_mut() {
        if sle.is_cancelled || sle.actual_qty.is_zero() {
            continue;
        }
        let item = row_of(ctx, "Item", s(&sle.item_code))?;
        if !bundle::is_tracked(&item) {
            continue;
        }
        let Some(date) = sle.posting_date else {
            continue;
        };
        let detail = s(&sle.voucher_detail_no).to_string();
        let row = row_of(ctx, child_doctype, &detail)?;
        let source = copy_from.get(&detail).cloned().unwrap_or_default();
        // baris transfer menyimpan bundle keluar; entri masuknya selalu disalin dari sana
        let chosen = |key: &str| {
            if source.is_empty() {
                text(&row, key).to_string()
            } else {
                String::new()
            }
        };
        let request = Request {
            item_code: s(&sle.item_code).to_string(),
            warehouse: s(&sle.warehouse).to_string(),
            company: s(&sle.company).to_string(),
            voucher_type: s(&sle.voucher_type).to_string(),
            voucher_no: s(&sle.voucher_no).to_string(),
            voucher_detail_no: detail.clone(),
            posting_datetime: posting_datetime(date, sle.posting_time),
            qty: float(sle.actual_qty),
            rate: float(sle.incoming_rate),
            bundle: chosen("serial_and_batch_bundle"),
            batch_no: chosen("batch_no"),
            serial_nos: serial_nos(&chosen("serial_no")),
            copy_from: source.clone(),
        };
        let name = bundle::attach(ctx, &request)?;
        if source.is_empty() {
            store::set_value(
                ctx.store,
                child_doctype,
                &detail,
                &[("serial_and_batch_bundle", Value::from(name.as_str()))],
            )?;
        }
        sle.serial_and_batch_bundle = Some(name.clone());
        bundles.insert(detail, name);
    }
    Ok(bundles)
}
