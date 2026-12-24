//! Tax Withholding Details (ACC-07-053) dan TDS Computation Summary (ACC-07-052), dari Tax Withholding Entry.

use std::collections::{BTreeMap, BTreeSet};

use erp_accounts_core::controllers::get_fiscal_year;
use frappe_core::meta::serde_json::Value;
use frappe_core::report::{Column, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Error, Result, permissions};

use crate::reports::{date, get, num, number, text, throw, validate_date_range};

fn check_range(filters: &Row) -> Result<()> {
    if date(filters, "from_date").is_none() || date(filters, "to_date").is_none() {
        return throw("From Date and To Date are mandatory");
    }
    validate_date_range(filters)
}

/// Pihak yang boleh dibaca pengguna, per (party_type, nama).
fn permitted_parties(ctx: &mut Ctx<'_>, entries: &[Row]) -> Result<BTreeSet<(String, String)>> {
    let mut kinds = BTreeSet::new();
    for entry in entries {
        if !get(entry, "party").is_empty() {
            kinds.insert(get(entry, "party_type").to_string());
        }
    }
    let mut permitted = BTreeSet::new();
    for kind in kinds {
        if !ctx.registry.has(&kind) {
            continue;
        }
        match permissions::get_list(ctx, &kind, &[]) {
            Ok(rows) => permitted.extend(rows.iter().map(|r| (kind.clone(), text(r.get("name"))))),
            Err(Error::PermissionDenied(_)) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(permitted)
}

/// Baris laporan rinci, terurut kategori, tanggal potong, dan voucher potong.
fn details(ctx: &mut Ctx<'_>, filters: &Row) -> Result<Vec<Row>> {
    let (from, to) = (date(filters, "from_date"), date(filters, "to_date"));
    let mut query: Vec<(&str, Value)> = vec![("docstatus", Value::from(1))];
    for key in ["company", "party_type", "party"] {
        if !get(filters, key).is_empty() {
            query.push((key, Value::from(get(filters, key))));
        }
    }
    let entries: Vec<Row> = ctx
        .store
        .find("Tax Withholding Entry", &query)?
        .into_iter()
        .filter(|e| {
            let day = date(e, "withholding_date");
            day.is_some()
                && day >= from
                && day <= to
                && !get(e, "withholding_name").is_empty()
                && get(e, "status") != "Duplicate"
        })
        .collect();
    let permitted = permitted_parties(ctx, &entries)?;
    let mut rows = Vec::new();
    for entry in entries {
        let (kind, party) = (
            get(&entry, "party_type").to_string(),
            get(&entry, "party").to_string(),
        );
        if !party.is_empty() && !permitted.contains(&(kind.clone(), party.clone())) {
            continue;
        }
        let mut row = Row::new();
        let mut copy = |to: &str, from: &str| {
            row.insert(to.into(), entry.get(from).cloned().unwrap_or(Value::Null));
        };
        copy("party_type", "party_type");
        copy("party", "party");
        copy("tax_withholding_category", "tax_withholding_category");
        copy("total_amount", "taxable_amount");
        copy("rate", "tax_rate");
        copy("tax_amount", "withholding_amount");
        copy("taxable_date", "taxable_date");
        copy("transaction_date", "withholding_date");
        for (to, from) in [
            ("tax_id", "tax_id"),
            ("transaction_type", "taxable_doctype"),
            ("ref_no", "taxable_name"),
            ("withholding_doctype", "withholding_doctype"),
            ("withholding_name", "withholding_name"),
        ] {
            row.insert(to.into(), Value::from(get(&entry, from)));
        }
        add_document_info(ctx, &mut row)?;
        add_party_info(ctx, &mut row, &kind, &party)?;
        rows.push(row);
    }
    rows.sort_by(|a, b| {
        let key = |r: &Row| {
            (
                get(r, "tax_withholding_category").to_string(),
                get(r, "transaction_date").to_string(),
                get(r, "withholding_name").to_string(),
            )
        };
        key(a).cmp(&key(b))
    });
    Ok(rows)
}

fn find_one(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Option<Row>> {
    if name.is_empty() || !ctx.registry.has(doctype) {
        return Ok(None);
    }
    Ok(ctx
        .store
        .find(doctype, &[("name", Value::from(name))])?
        .into_iter()
        .next())
}

fn add_document_info(ctx: &mut Ctx<'_>, row: &mut Row) -> Result<()> {
    let doctype = get(row, "transaction_type").to_string();
    let fields: &[(&str, &str)] = match doctype.as_str() {
        "Purchase Invoice" => &[
            ("grand_total", "grand_total"),
            ("base_total", "base_total"),
            ("supplier_invoice_no", "bill_no"),
            ("supplier_invoice_date", "bill_date"),
        ],
        "Sales Invoice" => &[("grand_total", "grand_total"), ("base_total", "base_total")],
        "Payment Entry" => &[
            ("grand_total", "paid_amount_after_tax"),
            ("base_total", "base_paid_amount"),
        ],
        "Journal Entry" => &[("grand_total", "total_debit"), ("base_total", "total_debit")],
        _ => return Ok(()),
    };
    let name = get(row, "ref_no").to_string();
    if let Some(doc) = find_one(ctx, &doctype, &name)? {
        for (to, from) in fields {
            row.insert((*to).into(), doc.get(*from).cloned().unwrap_or(Value::Null));
        }
    }
    Ok(())
}

fn add_party_info(ctx: &mut Ctx<'_>, row: &mut Row, kind: &str, party: &str) -> Result<()> {
    let (entity, name) = match kind {
        "Supplier" => ("supplier_type", "supplier_name"),
        "Customer" => ("customer_type", "customer_name"),
        _ => return Ok(()),
    };
    if let Some(doc) = find_one(ctx, kind, party)? {
        row.insert("party_entity_type".into(), Value::from(get(&doc, entity)));
        row.insert("party_name".into(), Value::from(get(&doc, name)));
    }
    Ok(())
}

fn column(name: &str, label: &str, fieldtype: &str, width: u32) -> Column {
    let mut column = Column::new(name, label, fieldtype);
    column.width = Some(width);
    column
}

fn linked(mut column: Column, options: &str) -> Column {
    column.options = Some(options.to_string());
    column
}

fn party_label(filters: &Row) -> &str {
    match get(filters, "party_type") {
        "" => "Party",
        kind => kind,
    }
}

/// `tax_withholding_details.execute`.
pub fn tax_withholding_details(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    check_range(filters)?;
    let party = party_label(filters);
    let columns = vec![
        linked(
            column("tax_withholding_category", "Tax Withholding Category", "Link", 90),
            "Tax Withholding Category",
        ),
        column("tax_id", "Tax Id", "Data", 60),
        column("party_name", &format!("{party} Name"), "Data", 180),
        linked(column("party", party, "Dynamic Link", 180), "party_type"),
        column("party_entity_type", &format!("{party} Type"), "Data", 100),
        column("supplier_invoice_no", "Supplier Invoice No", "Data", 120),
        column("supplier_invoice_date", "Supplier Invoice Date", "Date", 120),
        column("rate", "Tax Rate %", "Percent", 60),
        column("total_amount", "Taxable Amount", "Currency", 120),
        column("tax_amount", "Tax Amount", "Currency", 120),
        column("base_total", "Total (Company Currency)", "Currency", 150),
        column(
            "grand_total",
            "Grand Total (Transaction Currency)",
            "Currency",
            170,
        ),
        column("taxable_date", "Reference Date", "Date", 100),
        linked(
            column("transaction_type", "Transaction Type", "Link", 130),
            "DocType",
        ),
        linked(
            column("ref_no", "Reference No.", "Dynamic Link", 180),
            "transaction_type",
        ),
        column("transaction_date", "Date of Transaction", "Date", 100),
        linked(
            column("withholding_name", "Withholding Document", "Dynamic Link", 150),
            "withholding_doctype",
        ),
    ];
    Ok(ReportResult {
        columns,
        result: details(ctx, filters)?,
        ..ReportResult::default()
    })
}

/// `tds_computation_summary.execute`: digabung per pihak, kategori, dan tarif.
pub fn tds_computation_summary(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    check_range(filters)?;
    let company = Some(get(filters, "company")).filter(|c| !c.is_empty());
    let year = |ctx: &mut Ctx<'_>, key: &str| -> Result<String> {
        match date(filters, key) {
            Some(day) => Ok(get_fiscal_year(ctx, day, company)?.0),
            None => throw("From Date and To Date are mandatory"),
        }
    };
    if year(ctx, "from_date")? != year(ctx, "to_date")? {
        return throw("From Date and To Date lie in different Fiscal Year");
    }
    let mut order: Vec<String> = Vec::new();
    let mut grouped: BTreeMap<String, (Row, f64, f64)> = BTreeMap::new();
    for row in details(ctx, filters)? {
        let key = format!(
            "{}\u{1f}{}\u{1f}{}\u{1f}{}",
            get(&row, "party_type"),
            get(&row, "party"),
            get(&row, "tax_withholding_category"),
            num(&row, "rate")
        );
        let bucket = grouped.entry(key.clone()).or_insert_with(|| {
            order.push(key);
            let mut head = Row::new();
            for field in [
                "tax_id",
                "party",
                "party_type",
                "party_name",
                "tax_withholding_category",
                "party_entity_type",
                "rate",
            ] {
                head.insert(field.into(), row.get(field).cloned().unwrap_or(Value::Null));
            }
            (head, 0.0, 0.0)
        });
        bucket.1 += num(&row, "total_amount");
        bucket.2 += num(&row, "tax_amount");
    }
    let result = order
        .iter()
        .filter_map(|key| grouped.remove(key))
        .map(|(mut row, total, tax)| {
            row.insert("total_amount".into(), number(total));
            row.insert("tax_amount".into(), number(tax));
            row
        })
        .collect();
    let party = party_label(filters);
    let columns = vec![
        column("tax_id", "Tax Id", "Data", 90),
        linked(column("party", party, "Dynamic Link", 180), "party_type"),
        column("party_name", &format!("{party} Name"), "Data", 180),
        linked(
            column(
                "tax_withholding_category",
                "Tax Withholding Category",
                "Link",
                180,
            ),
            "Tax Withholding Category",
        ),
        column("party_entity_type", &format!("{party} Type"), "Data", 180),
        column("rate", "Tax Rate %", "Percent", 120),
        column("total_amount", "Total Taxable Amount", "Float", 120),
        column("tax_amount", "Tax Amount", "Float", 120),
    ];
    Ok(ReportResult {
        columns,
        result,
        ..ReportResult::default()
    })
}
