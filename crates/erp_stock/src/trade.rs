//! Purchase Receipt (STK-05-008, sebagian) dan Delivery Note (STK-05-001, sebagian): barang masuk dari supplier
//! dan keluar ke customer. Validasi memakai mesin transaksi bersama (`erp_transactions`): nilai bawaan pihak dan
//! item, Pricing Rule, pajak dan diskon, rate valuasi, dan Quality Inspection wajib.
//!
//! GL perpetual inventory: Purchase Receipt lihat [`crate::purchase_receipt_gl`]; Delivery Note memakai composer
//! dasar (`erp_transactions::stock_gl`): persediaan lawan beban (HPP).
//!
//! Transfer internal (pihak internal yang mewakili company dokumen) memindahkan stok antar gudang:
//! `target_warehouse` di Delivery Note, `from_warehouse` di Purchase Receipt ([`crate::internal_transfer`]).
//!
//! Belum (ditolak): retur transfer internal, barang ditolak, subkontrak, product bundle, dan penautan ke
//! invoice dari dokumen ini.

use std::collections::HashMap;

use erp_accounts_core::general_ledger::{PostingOptions, reverse_gl_entries};
use erp_stock_core::StockLedgerEntry;
use erp_stock_core::ledger::{make_sl_entries, posting_datetime};
use erp_stock_core::putaway::validate_putaway_capacity;
use erp_transactions::order_links::{DN_SO, PR_PO, apply, to_rows, validate};
use erp_transactions::set_missing::{clear_unset_prices, set_missing_values};
use erp_transactions::stock_gl::GlOptions;
use erp_transactions::uom::conversion_factor;
use erp_transactions::value::{put, record, rows_mut};
use erp_transactions::{accounts_controller, buying_controller, selling_controller, stock_controller};
use frappe_core::document::Controller;
use frappe_core::meta::DocStatus;
use frappe_core::meta::chrono::NaiveDateTime;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::num::flt;
use frappe_core::single;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Result};

use crate::budget::{make_gl_entries, make_stock_gl_entries};
use crate::common::{decimal, flag, float, number, row_of, s, set, text, throw};
use crate::repost::repost;
use crate::tracking::attach_bundles;
use crate::{
    DeliveryNote, PurchaseReceipt, inspection, internal_transfer, packing_slip, purchase_receipt_gl, returns,
    stock_reservation,
};

/// Entri aktif satu voucher.
fn ledger(ctx: &mut Ctx<'_>, voucher_type: &str, voucher_no: &str) -> Result<Vec<Row>> {
    ctx.store.find(
        "Stock Ledger Entry",
        &[
            ("voucher_type", Value::from(voucher_type)),
            ("voucher_no", Value::from(voucher_no)),
            ("is_cancelled", Value::from(0)),
        ],
    )
}

/// Item stok (bukan jasa). Product Bundle belum didukung.
fn is_stock_item(ctx: &mut Ctx<'_>, idx: usize, code: &str) -> Result<(bool, Row)> {
    let Some(item) = store::get(ctx.store, "Item", code)? else {
        return throw(format!("Row #{idx}: Item {code} not found."));
    };
    // Product Bundle dipecah menjadi isinya (packed items) di Python; belum diport.
    if ctx.registry.has("Product Bundle") {
        let filters = [("new_item_code", Value::from(code)), ("disabled", Value::from(0))];
        if !ctx.store.find("Product Bundle", &filters)?.is_empty() {
            return throw(format!(
                "Row #{idx}: Item {code}: Product Bundle is not supported yet"
            ));
        }
    }
    Ok((flag(&item, "is_stock_item"), item))
}

/// Bagian kepala yang sama untuk kedua dokumen. Mengisi kurs dan waktu, mengembalikan baris Company.
macro_rules! prepare {
    ($doc:ident, $ctx:ident, $party:ident, $party_label:literal, $label:literal) => {{
        let Some(company_name) = set(&$doc.company).map(str::to_string) else {
            return throw("Company is required");
        };
        let company = row_of($ctx, "Company", &company_name)?;
        if set(&$doc.$party).is_none() {
            return throw(concat!($party_label, " is required"));
        }
        if $doc.items.is_empty() {
            return throw("Items table cannot be empty");
        }
        if $doc.is_return && set(&$doc.return_against).is_none() {
            return throw(concat!(
                "Return without Return Against is not supported yet for ",
                $label
            ));
        }
        let company_currency = text(&company, "default_currency").to_string();
        if set(&$doc.currency).is_none() {
            $doc.currency = Some(company_currency.clone());
        }
        if s(&$doc.currency) == company_currency {
            $doc.conversion_rate = Decimal::ONE;
        } else if $doc.conversion_rate.is_zero() {
            return throw("Conversion Rate is required");
        }
        if set(&$doc.price_list_currency).is_none() {
            $doc.price_list_currency.clone_from(&$doc.currency);
        }
        if $doc.plc_conversion_rate.is_zero() {
            $doc.plc_conversion_rate = Decimal::ONE;
        }
        if !$doc.set_posting_time || $doc.posting_date.is_none() {
            let now = $ctx.now();
            $doc.posting_date = Some(now.date());
            $doc.posting_time = Some(now.time());
        }
        company
    }};
}

fn text_of<'v>(v: &'v Value, key: &str) -> &'v str {
    erp_transactions::value::text(v, key)
}

fn float_of(v: &Value, key: &str) -> f64 {
    erp_transactions::value::float(v, key)
}

/// Lengkapi baris item: satuan, qty stok, gudang, cost center, dan akun beban (penjualan).
fn complete_rows(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &mut Value,
    company: &Row,
    at: NaiveDateTime,
) -> Result<()> {
    let selling = doctype == "Delivery Note";
    let internal = erp_transactions::value::flag(
        doc,
        if selling {
            "is_internal_customer"
        } else {
            "is_internal_supplier"
        },
    ) && text_of(doc, "represents_company") == text(company, "name");
    if internal {
        if erp_transactions::value::flag(doc, "is_return") {
            return throw("Return of an internal transfer is not supported yet");
        }
        if text_of(doc, "currency") != text(company, "default_currency") {
            return throw("Internal transfers can only be done in company's default currency");
        }
    }
    let is_return = erp_transactions::value::flag(doc, "is_return");
    let warehouse = text_of(doc, "set_warehouse").to_string();
    let header_center = text_of(doc, "cost_center").to_string();
    let cost_center = if header_center.is_empty() {
        text(company, "cost_center").to_string()
    } else {
        header_center
    };
    let expense = text(company, "default_expense_account").to_string();
    let mut items = rows_mut(doc, "items").map(std::mem::take).unwrap_or_default();
    for (i, row) in items.iter_mut().enumerate() {
        let idx = i + 1;
        let code = text_of(row, "item_code").to_string();
        let (stock, item) = is_stock_item(ctx, idx, &code)?;
        if text_of(row, "item_name").is_empty() {
            put(row, "item_name", text(&item, "item_name"));
        }
        let stock_uom = text(&item, "stock_uom").to_string();
        put(row, "stock_uom", stock_uom.clone());
        if text_of(row, "uom").is_empty() {
            put(row, "uom", stock_uom.clone());
        }
        let factor = conversion_factor(ctx, &code, text_of(row, "uom"), &stock_uom)?;
        put(row, "conversion_factor", number(factor));
        let qty = float_of(row, "qty");
        if qty < 0.0 && !is_return {
            return throw(format!("Row #{idx}: Quantity must be positive"));
        }
        if float_of(row, "rate") < 0.0 {
            return throw(format!("Row #{idx}: Rate cannot be negative"));
        }
        put(row, "stock_qty", number(decimal(qty * float(factor))));
        if text_of(row, "warehouse").is_empty() && !warehouse.is_empty() {
            put(row, "warehouse", warehouse.clone());
        }
        if stock && text_of(row, "warehouse").is_empty() {
            return throw(format!("Row #{idx}: Warehouse is required for stock Item {code}"));
        }
        if text_of(row, "cost_center").is_empty() && !cost_center.is_empty() {
            put(row, "cost_center", cost_center.clone());
        }
        if (selling || !stock) && text_of(row, "expense_account").is_empty() && !expense.is_empty() {
            put(row, "expense_account", expense.clone());
        }
        let other = if selling {
            "target_warehouse"
        } else {
            "from_warehouse"
        };
        if !internal {
            // `validate_internal_transfer_warehouse`
            put(row, other, Value::Null);
            continue;
        }
        let other = text_of(row, other).to_string();
        if other.is_empty() {
            let label = if selling { "Target" } else { "From" };
            return throw(format!(
                "Row {idx}: {label} Warehouse is mandatory for internal transfers"
            ));
        }
        if !selling {
            if other == text_of(row, "warehouse") {
                return throw(format!(
                    "Row #{idx}: From Warehouse and Accepted Warehouse cannot be same."
                ));
            }
            internal_transfer::set_incoming_rate(ctx, row, text(company, "name"), at)?;
        }
    }
    if let Some(slot) = rows_mut(doc, "items") {
        *slot = items;
    }
    Ok(())
}

/// Validasi bersama (`BuyingController`/`SellingController.validate`) atas dokumen dalam bentuk JSON.
fn validate_transaction(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &mut Value,
    company: &Row,
    at: NaiveDateTime,
) -> Result<()> {
    let selling = doctype == "Delivery Note";
    for (i, row) in rows_mut(doc, "items").into_iter().flatten().enumerate() {
        put(row, "idx", i + 1);
    }
    let (party_type, party_field, price_field) = if selling {
        ("Customer", "customer", "selling_price_list")
    } else {
        ("Supplier", "supplier", "buying_price_list")
    };
    // nilai bawaan pihak, harga price list, Pricing Rule, dan pajak template
    let party = text_of(doc, party_field).to_string();
    if record(ctx, party_type, &party)?.is_some() {
        // field bertipe yang belum diisi bernilai 0, padahal `set_missing_values` mengisi yang kosong
        clear_unset_prices(doc);
        set_missing_values(ctx, doctype, doc, true)?;
        // baris tanpa harga price list kembali ke bawaan struct (NULL tidak bisa dibaca sebagai angka)
        for row in rows_mut(doc, "items").into_iter().flatten() {
            if let Some(row) = row.as_object_mut() {
                row.retain(|key, value| key != "price_list_rate" || !value.is_null());
            }
        }
    }
    complete_rows(ctx, doctype, doc, company, at)?;
    stock_controller::validate_items_exist(ctx, doc)?;
    stock_controller::validate_warehouse(ctx, doc)?;
    stock_controller::validate(ctx, doctype, doc)?;
    accounts_controller::validate_qty_is_not_zero(doctype, doc, false)?;
    accounts_controller::validate_date_with_fiscal_year(ctx, doctype, doc)?;
    let price_list = text_of(doc, price_field).to_string();
    if record(ctx, "Price List", &price_list)?.is_some() {
        accounts_controller::validate_price_list(ctx, doctype, doc, false)?;
    }
    accounts_controller::validate_enabled_taxes_and_charges(ctx, doctype, doc)?;
    accounts_controller::validate_tax_account_company(ctx, doc)?;
    if selling {
        selling_controller::validate(ctx, doctype, doc)?;
        stock_controller::check_for_on_hold_or_closed_status(
            ctx,
            doc,
            "Sales Order",
            "against_sales_order",
            None,
        )?;
    } else {
        accounts_controller::ensure_supplier_is_not_blocked(ctx, doctype, doc)?;
        selling_controller::validate_item_type(ctx, doc, "is_purchase_item", "purchase")?;
        stock_controller::check_for_on_hold_or_closed_status(
            ctx,
            doc,
            "Purchase Order",
            "purchase_order",
            None,
        )?;
    }
    if !selling && erp_transactions::value::flag(doc, "is_return") {
        returns::set_returned_valuation_charges(ctx, doc)?;
    }
    erp_transactions::apply::calculate_value(ctx, doctype, text(company, "default_currency"), doc)?;
    accounts_controller::validate_grand_total_not_negative(ctx, doctype, doc)?;
    if selling {
        let previous = record(ctx, doctype, text_of(doc, "name"))?;
        selling_controller::calculate_commission(ctx, doctype, doc, previous.as_ref())?;
        selling_controller::calculate_contribution(ctx, doctype, doc, previous.as_ref())?;
    } else {
        let by_item = erp_transactions::value::rows(doc, "taxes").iter().any(|t| {
            matches!(text_of(t, "category"), "Valuation" | "Valuation and Total")
                && buying_controller::is_valued_by_item_wise_tax(t)
        });
        if by_item {
            return throw("Valuation charges allocated per item are not supported yet");
        }
        buying_controller::update_valuation_rate(ctx, doctype, doc)?;
        set_provisional_accounts(doc, company)?;
    }
    if erp_transactions::value::flag(doc, "is_return") {
        returns::validate(ctx, doctype, doc)?;
    }
    inspection::validate(ctx, doctype, doc)
}

/// `validate_provisional_expense_account`: akun sementara untuk penerimaan item non-stok.
fn set_provisional_accounts(doc: &mut Value, company: &Row) -> Result<()> {
    if !flag(company, "enable_provisional_accounting_for_non_stock_items") {
        return Ok(());
    }
    let account = text(company, "default_provisional_account");
    if account.is_empty() {
        return throw(format!(
            "Please set Default Provisional Account in Company {}",
            text(company, "name")
        ));
    }
    for row in rows_mut(doc, "items").into_iter().flatten() {
        if text_of(row, "provisional_expense_account").is_empty() {
            put(row, "provisional_expense_account", account);
        }
    }
    Ok(())
}

fn status_of(docstatus: DocStatus, is_return: bool) -> Option<String> {
    Some(
        match docstatus {
            DocStatus::Draft => "Draft",
            DocStatus::Submitted if is_return => "Return",
            DocStatus::Submitted => "To Bill",
            DocStatus::Cancelled => "Cancelled",
        }
        .into(),
    )
}

/// `attach_bundles` dengan serial/batch baris retur diambil dari baris asal.
fn attach_returnable(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    against: &str,
    is_return: bool,
    entries: &mut [StockLedgerEntry],
) -> Result<()> {
    let child = format!("{doctype} Item");
    let copies = if is_return {
        returns::tracking(ctx, doctype, against, entries)?
    } else {
        HashMap::new()
    };
    let bundles = attach_bundles(ctx, &child, entries, &copies)?;
    // `attach_bundles` tidak menulis bundle salinan ke baris (dipakai untuk kaki masuk transfer)
    for detail in copies.keys() {
        if let Some(name) = bundles.get(detail) {
            store::set_value(
                ctx.store,
                &child,
                detail,
                &[("serial_and_batch_bundle", Value::from(name.as_str()))],
            )?;
        }
    }
    Ok(())
}

impl PurchaseReceipt {
    /// Entri stok untuk baris item stok.
    fn entries(&self, ctx: &mut Ctx<'_>) -> Result<Vec<StockLedgerEntry>> {
        let cancelled = self.base.docstatus == DocStatus::Cancelled;
        let mut entries = Vec::new();
        for (i, row) in self.items.iter().enumerate() {
            if !is_stock_item(ctx, i + 1, s(&row.item_code))?.0 {
                continue;
            }
            // retur keluar pada rate masuk penerimaan asal
            let (incoming_rate, outgoing_rate) = if self.is_return {
                let detail = s(&row.purchase_receipt_item);
                let rate = returns::original_rate(ctx, "Purchase Receipt", s(&self.return_against), detail)?;
                (Decimal::ZERO, decimal(rate))
            } else {
                (row.valuation_rate, Decimal::ZERO)
            };
            if set(&row.from_warehouse).is_some() {
                // transfer internal: keluar dari gudang asal; rate masuk mengikuti nilai keluarnya
                entries.push(StockLedgerEntry {
                    item_code: row.item_code.clone(),
                    warehouse: row.from_warehouse.clone(),
                    company: self.company.clone(),
                    posting_date: self.posting_date,
                    posting_time: self.posting_time,
                    voucher_type: Some("Purchase Receipt".into()),
                    voucher_no: Some(self.base.name.clone()),
                    voucher_detail_no: Some(row.base.name.clone()),
                    actual_qty: -row.stock_qty,
                    is_cancelled: cancelled,
                    ..StockLedgerEntry::default()
                });
            }
            entries.push(StockLedgerEntry {
                item_code: row.item_code.clone(),
                warehouse: row.warehouse.clone(),
                company: self.company.clone(),
                posting_date: self.posting_date,
                posting_time: self.posting_time,
                voucher_type: Some("Purchase Receipt".into()),
                voucher_no: Some(self.base.name.clone()),
                voucher_detail_no: Some(row.base.name.clone()),
                actual_qty: row.stock_qty,
                incoming_rate,
                outgoing_rate,
                is_cancelled: cancelled,
                ..StockLedgerEntry::default()
            });
        }
        Ok(entries)
    }
}

impl Controller for PurchaseReceipt {
    fn ignore_linked_doctypes(&self) -> &[&str] {
        &[
            "GL Entry",
            "Stock Ledger Entry",
            "Repost Item Valuation",
            "Serial and Batch Bundle",
        ]
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.items.iter().any(|r| set(&r.purchase_invoice).is_some()) {
            return throw("Linking to Purchase Invoice is not supported yet");
        }
        if self.is_subcontracted {
            return throw("Subcontracting is not supported yet for Purchase Receipt");
        }
        let company = prepare!(self, ctx, supplier, "Supplier", "Purchase Receipt");
        for (i, row) in self.items.iter_mut().enumerate() {
            if !row.rejected_qty.is_zero() {
                return throw(format!("Row #{}: Rejected Qty is not supported yet", i + 1));
            }
            row.received_qty = row.qty;
        }
        let supplier = s(&self.supplier).to_string();
        (self.is_internal_supplier, self.represents_company) =
            internal_transfer::party_flags(ctx, "Supplier", &supplier)?;
        if set(&self.buying_price_list).is_none() && ctx.registry.has("Buying Settings") {
            let list = single::get_value(ctx, "Buying Settings", "buying_price_list")?;
            self.buying_price_list = list.as_str().filter(|v| !v.is_empty()).map(str::to_string);
        }
        let mut doc = serde_json::to_value(&*self)?;
        let at = self
            .posting_date
            .map_or_else(|| ctx.now(), |d| posting_datetime(d, self.posting_time));
        validate_transaction(ctx, "Purchase Receipt", &mut doc, &company, at)?;
        *self = serde_json::from_value(doc)?;
        for row in &mut self.items {
            row.valuation_rate = decimal(float(row.valuation_rate));
        }
        let header = (s(&self.company), s(&self.currency), s(&self.supplier));
        validate(ctx, header, &to_rows(&self.items)?, &[PR_PO])?;
        if !self.is_return {
            validate_putaway_capacity(ctx, "Purchase Receipt", &to_rows(&self.items)?)?;
        }
        self.status = status_of(self.base.docstatus, self.is_return);
        Ok(())
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut entries = self.entries(ctx)?;
        let against = s(&self.return_against).to_string();
        let revalued = if self.items.iter().any(|r| set(&r.from_warehouse).is_some()) {
            if let Some(note) = set(&self.inter_company_reference).map(str::to_string) {
                let at = self
                    .posting_date
                    .map_or_else(|| ctx.now(), |d| posting_datetime(d, self.posting_time));
                internal_transfer::validate_posting_datetime(ctx, &note, at)?;
                internal_transfer::validate_received_qty(ctx, &note)?;
            }
            let (outward, mut inward): (Vec<_>, Vec<_>) =
                entries.into_iter().partition(|e| e.actual_qty.is_sign_negative());
            // landed cost per unit menempel di rate masuk
            for sle in &mut inward {
                sle.incoming_rate = decimal(
                    self.items
                        .iter()
                        .find(|r| sle.voucher_detail_no.as_deref() == Some(r.base.name.as_str()))
                        .filter(|r| !r.stock_qty.is_zero())
                        .map_or(0.0, |r| float(r.landed_cost_voucher_amount) / float(r.stock_qty)),
                );
            }
            internal_transfer::post(ctx, "Purchase Receipt", &self.base.name, outward, inward)?
        } else {
            attach_returnable(ctx, "Purchase Receipt", &against, self.is_return, &mut entries)?;
            make_sl_entries(ctx, entries, false)?
        };
        repost(ctx, &revalued)?;
        let company = row_of(ctx, "Company", s(&self.company))?;
        if flag(&company, "enable_perpetual_inventory")
            || flag(&company, "enable_provisional_accounting_for_non_stock_items")
        {
            let gl_map = purchase_receipt_gl::compose(ctx, &serde_json::to_value(&*self)?)?;
            make_gl_entries(ctx, gl_map, PostingOptions::default())?;
        }
        let rows = to_rows(&self.items)?;
        if self.is_return {
            returns::update_original(ctx, "Purchase Receipt", &against, &rows)?;
        }
        apply(ctx, &self.base.name, true, &rows, &[PR_PO])
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let entries = self.entries(ctx)?;
        let revalued = make_sl_entries(ctx, entries, false)?;
        repost(ctx, &revalued)?;
        store::set_value(
            ctx.store,
            "Purchase Receipt",
            &self.base.name,
            &[("status", Value::from("Cancelled"))],
        )?;
        reverse_gl_entries(
            ctx,
            "Purchase Receipt",
            &self.base.name,
            PostingOptions::default(),
        )?;
        let rows = to_rows(&self.items)?;
        if self.is_return {
            returns::update_original(ctx, "Purchase Receipt", s(&self.return_against), &rows)?;
        }
        apply(ctx, &self.base.name, false, &rows, &[PR_PO])
    }
}

impl DeliveryNote {
    fn entries(&self, ctx: &mut Ctx<'_>) -> Result<Vec<StockLedgerEntry>> {
        let cancelled = self.base.docstatus == DocStatus::Cancelled;
        let mut entries = Vec::new();
        for (i, row) in self.items.iter().enumerate() {
            if !is_stock_item(ctx, i + 1, s(&row.item_code))?.0 {
                continue;
            }
            // retur masuk pada nilai keluar pengiriman asal
            let incoming_rate = if self.is_return {
                let detail = s(&row.dn_detail);
                decimal(returns::original_rate(
                    ctx,
                    "Delivery Note",
                    s(&self.return_against),
                    detail,
                )?)
            } else {
                Decimal::ZERO
            };
            entries.push(StockLedgerEntry {
                incoming_rate,
                item_code: row.item_code.clone(),
                warehouse: row.warehouse.clone(),
                company: self.company.clone(),
                posting_date: self.posting_date,
                posting_time: self.posting_time,
                voucher_type: Some("Delivery Note".into()),
                voucher_no: Some(self.base.name.clone()),
                voucher_detail_no: Some(row.base.name.clone()),
                actual_qty: -row.stock_qty,
                is_cancelled: cancelled,
                ..StockLedgerEntry::default()
            });
            if set(&row.target_warehouse).is_some() {
                entries.push(StockLedgerEntry {
                    item_code: row.item_code.clone(),
                    warehouse: row.target_warehouse.clone(),
                    company: self.company.clone(),
                    posting_date: self.posting_date,
                    posting_time: self.posting_time,
                    voucher_type: Some("Delivery Note".into()),
                    voucher_no: Some(self.base.name.clone()),
                    voucher_detail_no: Some(row.base.name.clone()),
                    actual_qty: row.stock_qty,
                    is_cancelled: cancelled,
                    ..StockLedgerEntry::default()
                });
            }
        }
        Ok(entries)
    }

    /// `incoming_rate` baris = nilai keluar per unit stok.
    pub(crate) fn apply_outgoing_rates(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let posted = ledger(ctx, "Delivery Note", &self.base.name)?;
        for row in &mut self.items {
            if let Some(entry) = posted.iter().find(|e| {
                text(e, "voucher_detail_no") == row.base.name && text(e, "warehouse") == s(&row.warehouse)
            }) {
                let value = |k: &str| float(entry.get(k).map_or(Decimal::ZERO, flt));
                let qty = value("actual_qty");
                if qty != 0.0 {
                    row.incoming_rate = decimal((value("stock_value_difference") / qty).abs());
                    store::set_value(
                        ctx.store,
                        "Delivery Note Item",
                        &row.base.name,
                        &[("incoming_rate", number(row.incoming_rate))],
                    )?;
                }
            }
        }
        Ok(())
    }

    /// Persediaan (kredit) lawan beban/HPP (`DeliveryNoteGLComposer`).
    pub(crate) fn post_gl(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let options = GlOptions {
            enforce_pl_expense_account: false,
            ..GlOptions::default()
        };
        make_stock_gl_entries(ctx, "Delivery Note", &serde_json::to_value(self)?, &options)
    }
}

impl Controller for DeliveryNote {
    fn ignore_linked_doctypes(&self) -> &[&str] {
        &[
            "GL Entry",
            "Stock Ledger Entry",
            "Repost Item Valuation",
            "Serial and Batch Bundle",
        ]
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.items.iter().any(|r| set(&r.against_sales_invoice).is_some()) {
            return throw("Linking to Sales Invoice is not supported yet");
        }
        let company = prepare!(self, ctx, customer, "Customer", "Delivery Note");
        let customer = s(&self.customer).to_string();
        (self.is_internal_customer, self.represents_company) =
            internal_transfer::party_flags(ctx, "Customer", &customer)?;
        if set(&self.selling_price_list).is_none() && ctx.registry.has("Selling Settings") {
            let list = single::get_value(ctx, "Selling Settings", "selling_price_list")?;
            self.selling_price_list = list.as_str().filter(|v| !v.is_empty()).map(str::to_string);
        }
        let mut doc = serde_json::to_value(&*self)?;
        let at = self
            .posting_date
            .map_or_else(|| ctx.now(), |d| posting_datetime(d, self.posting_time));
        validate_transaction(ctx, "Delivery Note", &mut doc, &company, at)?;
        *self = serde_json::from_value(doc)?;
        let header = (s(&self.company), s(&self.currency), s(&self.customer));
        validate(ctx, header, &to_rows(&self.items)?, &[DN_SO])?;
        self.status = status_of(self.base.docstatus, self.is_return);
        Ok(())
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let entries = self.entries(ctx)?;
        packing_slip::validate_packed_qty(ctx, &self.base.name)?;
        let against = s(&self.return_against).to_string();
        let internal = self.items.iter().any(|r| set(&r.target_warehouse).is_some());
        let (mut outward, inward): (Vec<_>, Vec<_>) = entries
            .into_iter()
            .partition(|e| !internal || e.actual_qty.is_sign_negative());
        attach_returnable(ctx, "Delivery Note", &against, self.is_return, &mut outward)?;
        // reservasi dipotong lebih dulu supaya ledger hanya menjaga stok yang masih tercadang
        stock_reservation::deliver(ctx, &self.base.name)?;
        let revalued = if internal {
            internal_transfer::post(ctx, "Delivery Note", &self.base.name, outward, inward)?
        } else {
            make_sl_entries(ctx, outward, false)?
        };
        repost(ctx, &revalued)?;
        self.apply_outgoing_rates(ctx)?;
        self.post_gl(ctx)?;
        let rows = to_rows(&self.items)?;
        if self.is_return {
            returns::update_original(ctx, "Delivery Note", &against, &rows)?;
        }
        apply(ctx, &self.base.name, true, &rows, &[DN_SO])
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        packing_slip::cancel_packing_slips(ctx, &self.base.name)?;
        stock_reservation::give_back(ctx, &self.base.name)?;
        let entries = self.entries(ctx)?;
        let revalued = make_sl_entries(ctx, entries, false)?;
        repost(ctx, &revalued)?;
        store::set_value(
            ctx.store,
            "Delivery Note",
            &self.base.name,
            &[("status", Value::from("Cancelled"))],
        )?;
        reverse_gl_entries(ctx, "Delivery Note", &self.base.name, PostingOptions::default())?;
        let rows = to_rows(&self.items)?;
        if self.is_return {
            returns::update_original(ctx, "Delivery Note", s(&self.return_against), &rows)?;
        }
        apply(ctx, &self.base.name, false, &rows, &[DN_SO])
    }
}
