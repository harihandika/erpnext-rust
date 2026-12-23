//! Quality Inspection wajib pada transaksi stok. Port `stock/services/quality_inspection_service.py`
//! (`StockController.validate_inspection`): baris item yang butuh inspeksi harus punya Quality Inspection, dan saat
//! submit inspeksinya sudah disubmit dan diterima (sesuai Stock Settings).
//!
//! Peringatan (`msgprint` saat simpan, atau aksi "Warn") tidak ditampilkan.

use erp_transactions::value::{flag, int, record, rows, set, setting, setting_flag, text};
use frappe_core::meta::serde_json::Value;
use frappe_core::{Ctx, Error, Result};

const SETTINGS: &str = "Stock Settings";

/// `INSPECTION_FIELDNAME_MAP`.
fn required_field(doctype: &str) -> Option<&'static str> {
    match doctype {
        "Purchase Receipt" | "Purchase Invoice" | "Subcontracting Receipt" => {
            Some("inspection_required_before_purchase")
        }
        "Sales Invoice" | "Delivery Note" => Some("inspection_required_before_delivery"),
        _ => None,
    }
}

/// `stock_entry_row_requires_inspection`.
fn stock_entry_row_requires(purpose: &str, row: &Value) -> bool {
    let secondary = set(row, "secondary_item_type").is_some() || set(row, "valuation_type").is_some();
    match purpose {
        "Manufacture" | "Repack" | "Disassemble" if secondary => false,
        "Manufacture" => flag(row, "is_finished_item"),
        "Material Receipt" | "Repack" | "Receive from Customer" | "Subcontracting Return" => {
            set(row, "t_warehouse").is_some()
        }
        "Material Issue"
        | "Material Transfer"
        | "Material Transfer for Manufacture"
        | "Send to Subcontractor"
        | "Subcontracting Delivery"
        | "Disassemble" => {
            set(row, "s_warehouse").is_some() && set(row, "s_warehouse") != set(row, "t_warehouse")
        }
        _ => false,
    }
}

/// `validate_inspection` atas dokumen `doctype` dalam bentuk JSON.
pub(crate) fn validate(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value) -> Result<()> {
    let field = required_field(doctype);
    let stock_entry = doctype == "Stock Entry";
    if (field.is_none() && !stock_entry)
        || (stock_entry && !flag(doc, "inspection_required"))
        || (matches!(doctype, "Sales Invoice" | "Purchase Invoice") && !flag(doc, "update_stock"))
        || flag(doc, "is_return")
    {
        return Ok(());
    }
    let submitting = int(doc, "docstatus") == 1;
    let name = text(doc, "name").to_string();
    for (i, row) in rows(doc, "items").iter().enumerate() {
        let idx = i + 1;
        let code = text(row, "item_code").to_string();
        let inspection = match set(row, "quality_inspection") {
            Some(qi) => record(ctx, "Quality Inspection", qi)?,
            None => None,
        };
        if let Some(qi) = &inspection {
            if text(qi, "reference_type") != doctype || text(qi, "reference_name") != name {
                return Err(Error::validation(format!(
                    "Row #{idx}: Please select a valid Quality Inspection with Reference Type {doctype} and Reference \
                     Name {name}."
                )));
            }
            if text(qi, "item_code") != code {
                return Err(Error::validation(format!(
                    "Row #{idx}: Please select a valid Quality Inspection with Item Code {code}."
                )));
            }
        }
        let required = match field {
            Some(field) => record(ctx, "Item", &code)?.is_some_and(|item| flag(&item, field)),
            None => stock_entry_row_requires(text(doc, "purpose"), row),
        };
        if !required
            || (!stock_entry
                && setting_flag(
                    ctx,
                    SETTINGS,
                    "allow_to_make_quality_inspection_after_purchase_or_delivery",
                )?)
        {
            continue;
        }
        let Some(qi_name) = set(row, "quality_inspection") else {
            if submitting {
                return Err(Error::validation_kind(
                    "QualityInspectionRequiredError",
                    format!("Row #{idx}: Quality Inspection is required for Item {code}"),
                ));
            }
            continue;
        };
        if !submitting {
            continue;
        }
        let qi = inspection.unwrap_or(Value::Null);
        if int(&qi, "docstatus") != 1
            && setting(ctx, SETTINGS, "action_if_quality_inspection_is_not_submitted")?.as_str()
                == Some("Stop")
        {
            return Err(Error::validation_kind(
                "QualityInspectionNotSubmittedError",
                format!("Row #{idx}: Quality Inspection {qi_name} is not submitted for the item: {code}"),
            ));
        }
        if text(&qi, "status") != "Accepted"
            && setting(ctx, SETTINGS, "action_if_quality_inspection_is_rejected")?.as_str() == Some("Stop")
        {
            return Err(Error::validation_kind(
                "QualityInspectionRejectedError",
                format!("Row #{idx}: Quality Inspection {qi_name} was rejected for item {code}"),
            ));
        }
    }
    Ok(())
}
