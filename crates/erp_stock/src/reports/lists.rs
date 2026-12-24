//! Laporan Report Builder modul Stock (STK-07-023, 034, 035, 036): daftar field satu DocType dengan filter dan
//! urutan tetap. Isinya dari berkas `.json` laporan Python.

use frappe_core::meta::serde_json::Value;
use frappe_core::report::{Report, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result};

use super::{column, text};

struct List {
    doctype: &'static str,
    fields: &'static [&'static str],
    /// Field urutan dan arah menurun.
    order: (&'static str, bool),
    delivered_only: bool,
    with_amc: bool,
}

fn run(ctx: &mut Ctx<'_>, list: &List) -> Result<ReportResult> {
    let meta = ctx.registry.get(list.doctype)?;
    let columns = list
        .fields
        .iter()
        .map(|name| {
            if *name == "name" {
                return column("name", "ID", "Link", Some(list.doctype), 150);
            }
            if *name == "docstatus" {
                return column("docstatus", "Document Status", "Int", None, 100);
            }
            match meta.fields.iter().find(|f| f.fieldname == *name) {
                Some(f) => column(
                    name,
                    f.label.as_deref().unwrap_or(name),
                    &f.fieldtype.to_string(),
                    f.options.as_deref(),
                    150,
                ),
                None => column(name, name, "Data", None, 150),
            }
        })
        .collect();
    let mut rows = ctx.store.find(list.doctype, &[])?;
    if list.delivered_only {
        rows.retain(|r| text(r, "status") == "Delivered");
    }
    if list.with_amc {
        rows.retain(|r| !text(r, "amc_expiry_date").is_empty());
    }
    let (field, descending) = list.order;
    rows.sort_by(|a, b| {
        let found = text(a, field).cmp(text(b, field));
        if descending { found.reverse() } else { found }
    });
    let result = rows
        .into_iter()
        .map(|row| {
            list.fields
                .iter()
                .map(|f| ((*f).to_string(), row.get(*f).cloned().unwrap_or(Value::Null)))
                .collect::<Row>()
        })
        .collect();
    Ok(ReportResult {
        columns,
        result,
        ..ReportResult::default()
    })
}

const SERIAL_ROLES: &[&str] = &["Item Manager", "Stock Manager", "Stock User"];

/// Serial No Status (STK-07-035).
pub const SERIAL_NO_STATUS: Report = Report {
    name: "Serial No Status",
    ref_doctype: "Serial No",
    roles: SERIAL_ROLES,
    add_total_row: false,
    execute: |ctx, _| {
        run(
            ctx,
            &List {
                doctype: "Serial No",
                fields: &[
                    "name",
                    "serial_no",
                    "item_code",
                    "status",
                    "warehouse",
                    "item_name",
                    "description",
                    "item_group",
                    "brand",
                    "reference_name",
                    "reference_doctype",
                    "customer",
                ],
                order: ("serial_no", true),
                delivered_only: false,
                with_amc: false,
            },
        )
    },
};

/// Serial No Warranty Expiry (STK-07-036).
pub const SERIAL_NO_WARRANTY_EXPIRY: Report = Report {
    name: "Serial No Warranty Expiry",
    ref_doctype: "Serial No",
    roles: SERIAL_ROLES,
    add_total_row: false,
    execute: |ctx, _| {
        run(
            ctx,
            &List {
                doctype: "Serial No",
                fields: &[
                    "name",
                    "serial_no",
                    "item_code",
                    "item_name",
                    "customer",
                    "warranty_expiry_date",
                    "maintenance_status",
                    "item_group",
                    "brand",
                ],
                order: ("warranty_expiry_date", false),
                delivered_only: true,
                with_amc: false,
            },
        )
    },
};

/// Serial No Service Contract Expiry (STK-07-034).
pub const SERIAL_NO_SERVICE_CONTRACT_EXPIRY: Report = Report {
    name: "Serial No Service Contract Expiry",
    ref_doctype: "Serial No",
    roles: SERIAL_ROLES,
    add_total_row: false,
    execute: |ctx, _| {
        run(
            ctx,
            &List {
                doctype: "Serial No",
                fields: &[
                    "name",
                    "serial_no",
                    "item_code",
                    "amc_expiry_date",
                    "maintenance_status",
                    "item_name",
                    "description",
                    "item_group",
                    "brand",
                ],
                order: ("amc_expiry_date", false),
                delivered_only: true,
                with_amc: true,
            },
        )
    },
};

/// Item-wise Price List Rate (STK-07-023).
pub const ITEM_WISE_PRICE_LIST_RATE: Report = Report {
    name: "Item-wise Price List Rate",
    ref_doctype: "Item Price",
    roles: &["Sales Master Manager", "Purchase Master Manager"],
    add_total_row: false,
    execute: |ctx, _| {
        run(
            ctx,
            &List {
                doctype: "Item Price",
                fields: &[
                    "name",
                    "price_list",
                    "currency",
                    "item_code",
                    "brand",
                    "price_list_rate",
                    "docstatus",
                ],
                order: ("modified", false),
                delivered_only: false,
                with_amc: false,
            },
        )
    },
};
