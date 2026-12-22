//! Purchase Receipt (STK-05-008, sebagian) dan Delivery Note (STK-05-001, sebagian): barang masuk dari supplier
//! dan keluar ke customer. Port bagian inti controller dan GL composer masing-masing.
//!
//! GL perpetual inventory: Purchase Receipt mendebit persediaan dan mengkredit Stock Received But Not Billed
//! (selisih pembulatan ke akun penyesuaian stok); Delivery Note mengkredit persediaan dan mendebit beban (HPP).
//!
//! Belum (ditolak atau tidak dikerjakan): pajak dan diskon di dokumen ini, retur, barang ditolak, subkontrak,
//! transfer internal, serial/batch, product bundle, Purchase/Sales Order, penagihan (`per_billed`), dan inspeksi.

use erp_accounts_core::GlEntry;
use erp_accounts_core::controllers::get_fiscal_year;
use erp_accounts_core::general_ledger::{Posting, PostingOptions, make_gl_entries, reverse_gl_entries};
use erp_stock_core::StockLedgerEntry;
use erp_stock_core::ledger::make_sl_entries;
use erp_transactions::order_links::{DN_SO, PR_PO, apply, to_rows, validate};
use erp_transactions::taxes_and_totals::{Document, Item, Settings, calculate};
use erp_transactions::uom::conversion_factor;
use frappe_core::document::Controller;
use frappe_core::meta::DocStatus;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::Value;
use frappe_core::num::flt;
use frappe_core::single;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Result};

use crate::common::{
    Line, Precision, Voucher, decimal, flag, float, number, row_of, s, set, stock_gl_map, text, throw,
    warehouse_account,
};
use crate::repost::repost;
use crate::{DeliveryNote, PurchaseReceipt};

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

/// Total dokumen dari `calculate_taxes_and_totals` tanpa pajak.
fn totals(
    ctx: &Ctx<'_>,
    doctype: &str,
    currency: &str,
    company_currency: &str,
    rate: f64,
    items: Vec<Item>,
) -> Result<Document> {
    let settings = Settings {
        company_currency: company_currency.to_string(),
        rounding: ctx.numbers.rounding,
        currency_precision: ctx
            .numbers
            .currency_precision
            .unwrap_or(ctx.numbers.number_format_precision),
        float_precision: ctx.numbers.float_precision.filter(|p| *p > 0).unwrap_or(3),
        saving: true,
        ..Settings::default()
    };
    let mut document = Document {
        doctype: doctype.into(),
        currency: currency.into(),
        party_account_currency: currency.into(),
        conversion_rate: rate,
        items,
        ..Document::default()
    };
    calculate(&mut document, &settings)?;
    Ok(document)
}

/// Item stok (bukan jasa) dan tanpa serial/batch.
fn is_stock_item(ctx: &mut Ctx<'_>, idx: usize, code: &str) -> Result<(bool, Row)> {
    let Some(item) = store::get(ctx.store, "Item", code)? else {
        return throw(format!("Row #{idx}: Item {code} not found."));
    };
    if flag(&item, "has_serial_no") || flag(&item, "has_batch_no") {
        return throw(format!(
            "Row #{idx}: Item {code}: serial/batch is not supported yet"
        ));
    }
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
        for (used, what) in [
            ($doc.is_return, "Return"),
            (!$doc.taxes.is_empty(), "Taxes"),
            (
                !$doc.discount_amount.is_zero() || !$doc.additional_discount_percentage.is_zero(),
                "Discount",
            ),
        ] {
            if used {
                return throw(format!("{what} is not supported yet for {}", $label));
            }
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

/// Lengkapi baris item: satuan, qty stok, gudang, cost center.
macro_rules! rows {
    ($doc:ident, $ctx:ident, $company:ident) => {{
        let warehouse = $doc.set_warehouse.clone();
        let cost_center = set(&$doc.cost_center)
            .map(str::to_string)
            .or_else(|| Some(text(&$company, "cost_center").to_string()).filter(|v| !v.is_empty()));
        let mut items = Vec::new();
        for (i, row) in $doc.items.iter_mut().enumerate() {
            let idx = i + 1;
            let code = s(&row.item_code).to_string();
            let (stock, item) = is_stock_item($ctx, idx, &code)?;
            if set(&row.item_name).is_none() {
                row.item_name = Some(text(&item, "item_name").to_string());
            }
            row.stock_uom = Some(text(&item, "stock_uom").to_string());
            if set(&row.uom).is_none() {
                row.uom.clone_from(&row.stock_uom);
            }
            row.conversion_factor = conversion_factor(
                $ctx,
                &code,
                row.uom.as_deref().unwrap_or(""),
                row.stock_uom.as_deref().unwrap_or(""),
            )?;
            if row.qty <= Decimal::ZERO {
                return throw(format!("Row #{idx}: Quantity must be positive"));
            }
            if row.rate < Decimal::ZERO {
                return throw(format!("Row #{idx}: Rate cannot be negative"));
            }
            if !row.discount_amount.is_zero() || !row.discount_percentage.is_zero() {
                return throw(format!("Row #{idx}: Discount is not supported yet"));
            }
            row.stock_qty = row.qty * row.conversion_factor;
            if set(&row.warehouse).is_none() {
                row.warehouse.clone_from(&warehouse);
            }
            if stock && set(&row.warehouse).is_none() {
                return throw(format!("Row #{idx}: Warehouse is required for stock Item {code}"));
            }
            if set(&row.cost_center).is_none() {
                row.cost_center.clone_from(&cost_center);
            }
            items.push(Item {
                qty: float(row.qty),
                rate: float(row.rate),
                conversion_factor: float(row.conversion_factor),
                ..Item::default()
            });
        }
        items
    }};
}

/// Salin hasil perhitungan ke dokumen.
macro_rules! apply_totals {
    ($doc:ident, $result:ident) => {{
        for (row, out) in $doc.items.iter_mut().zip(&$result.items) {
            row.rate = decimal(out.rate);
            row.amount = decimal(out.amount);
            row.net_rate = decimal(out.net_rate);
            row.net_amount = decimal(out.net_amount);
            row.base_rate = decimal(out.base_rate);
            row.base_amount = decimal(out.base_amount);
            row.base_net_rate = decimal(out.base_net_rate);
            row.base_net_amount = decimal(out.base_net_amount);
        }
        $doc.total_qty = decimal($result.total_qty);
        $doc.total = decimal($result.total);
        $doc.base_total = decimal($result.base_total);
        $doc.net_total = decimal($result.net_total);
        $doc.base_net_total = decimal($result.base_net_total);
        $doc.grand_total = decimal($result.grand_total);
        $doc.base_grand_total = decimal($result.base_grand_total);
        $doc.rounded_total = decimal($result.rounded_total);
        $doc.base_rounded_total = decimal($result.base_rounded_total);
    }};
}

fn status_of(docstatus: DocStatus) -> Option<String> {
    Some(
        match docstatus {
            DocStatus::Draft => "Draft",
            DocStatus::Submitted => "To Bill",
            DocStatus::Cancelled => "Cancelled",
        }
        .into(),
    )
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
                incoming_rate: row.valuation_rate,
                is_cancelled: cancelled,
                ..StockLedgerEntry::default()
            });
        }
        Ok(entries)
    }

    /// Persediaan (debit) lawan Stock Received But Not Billed; selisih pembulatan ke akun penyesuaian.
    fn gl_map(&self, ctx: &mut Ctx<'_>) -> Result<Vec<Posting>> {
        let company = s(&self.company).to_string();
        let row = row_of(ctx, "Company", &company)?;
        let currency = text(&row, "default_currency").to_string();
        let not_billed = text(&row, "stock_received_but_not_billed").to_string();
        if not_billed.is_empty() {
            return throw(format!(
                "Please set Stock Received But Not Billed account in Company {company}"
            ));
        }
        let adjustment = text(&row, "stock_adjustment_account").to_string();
        let date = self.posting_date.unwrap_or_else(|| ctx.now().date());
        let fiscal_year = get_fiscal_year(ctx, date, Some(&company))?.0;
        let p = Precision::of(ctx);
        let posted = ledger(ctx, "Purchase Receipt", &self.base.name)?;
        let mut gl_map: Vec<Posting> = Vec::new();
        for item in &self.items {
            for entry in posted
                .iter()
                .filter(|e| text(e, "voucher_detail_no") == item.base.name)
            {
                let inventory = warehouse_account(ctx, text(entry, "warehouse"), &company)?;
                let value = entry.get("stock_value_difference").map_or(Decimal::ZERO, flt);
                let stock = p.money(float(value));
                let billed = p.money(float(item.base_net_amount));
                let mut lines = vec![(inventory.as_str(), stock), (not_billed.as_str(), -billed)];
                let difference = p.money(billed - stock);
                if difference != 0.0 {
                    if adjustment.is_empty() {
                        return throw(format!(
                            "Please set Stock Adjustment Account in Company {company}"
                        ));
                    }
                    lines.push((adjustment.as_str(), difference));
                }
                for (account, debit) in lines {
                    gl_map.push(
                        GlEntry {
                            company: self.company.clone(),
                            posting_date: Some(date),
                            fiscal_year: Some(fiscal_year.clone()),
                            voucher_type: Some("Purchase Receipt".into()),
                            voucher_no: Some(self.base.name.clone()),
                            account: Some(account.into()),
                            against: self.supplier.clone(),
                            cost_center: item.cost_center.clone(),
                            project: item.project.clone(),
                            remarks: Some("Accounting Entry for Stock".into()),
                            is_opening: Some("No".into()),
                            account_currency: Some(currency.clone()),
                            debit: decimal(debit),
                            debit_in_account_currency: decimal(debit),
                            transaction_currency: Some(currency.clone()),
                            transaction_exchange_rate: Decimal::ONE,
                            debit_in_transaction_currency: decimal(debit),
                            ..GlEntry::default()
                        }
                        .into(),
                    );
                }
            }
        }
        Ok(gl_map)
    }
}

impl Controller for PurchaseReceipt {
    fn ignore_linked_doctypes(&self) -> &[&str] {
        &["GL Entry", "Stock Ledger Entry", "Repost Item Valuation"]
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.items.iter().any(|r| set(&r.purchase_invoice).is_some()) {
            return throw("Linking to Purchase Invoice is not supported yet");
        }
        let company = prepare!(self, ctx, supplier, "Supplier", "Purchase Receipt");
        if set(&self.buying_price_list).is_none() && ctx.registry.has("Buying Settings") {
            let list = single::get_value(ctx, "Buying Settings", "buying_price_list")?;
            self.buying_price_list = list.as_str().filter(|v| !v.is_empty()).map(str::to_string);
        }
        if self.is_subcontracted {
            return throw("Subcontracting is not supported yet for Purchase Receipt");
        }
        for (i, row) in self.items.iter_mut().enumerate() {
            if !row.rejected_qty.is_zero() {
                return throw(format!("Row #{}: Rejected Qty is not supported yet", i + 1));
            }
            row.received_qty = row.qty;
        }
        let items = rows!(self, ctx, company);
        let result = totals(
            ctx,
            "Purchase Receipt",
            s(&self.currency),
            text(&company, "default_currency"),
            float(self.conversion_rate),
            items,
        )?;
        apply_totals!(self, result);
        let header = (s(&self.company), s(&self.currency), s(&self.supplier));
        validate(ctx, header, &to_rows(&self.items)?, &[PR_PO])?;
        for row in &mut self.items {
            row.valuation_rate = decimal(float(row.base_net_amount) / float(row.stock_qty));
        }
        self.status = status_of(self.base.docstatus);
        Ok(())
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let entries = self.entries(ctx)?;
        let revalued = make_sl_entries(ctx, entries, false)?;
        repost(ctx, &revalued)?;
        if flag(
            &row_of(ctx, "Company", s(&self.company))?,
            "enable_perpetual_inventory",
        ) {
            let gl_map = self.gl_map(ctx)?;
            make_gl_entries(ctx, gl_map, PostingOptions::default())?;
        }
        apply(ctx, &self.base.name, true, &to_rows(&self.items)?, &[PR_PO])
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
        apply(ctx, &self.base.name, false, &to_rows(&self.items)?, &[PR_PO])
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
            entries.push(StockLedgerEntry {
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
        }
        Ok(entries)
    }

    /// `incoming_rate` baris = nilai keluar per unit stok.
    pub(crate) fn apply_outgoing_rates(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let posted = ledger(ctx, "Delivery Note", &self.base.name)?;
        for row in &mut self.items {
            if let Some(entry) = posted
                .iter()
                .find(|e| text(e, "voucher_detail_no") == row.base.name)
            {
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

    /// Persediaan (kredit) lawan beban/HPP.
    pub(crate) fn post_gl(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !flag(
            &row_of(ctx, "Company", s(&self.company))?,
            "enable_perpetual_inventory",
        ) {
            return Ok(());
        }
        let posted = ledger(ctx, "Delivery Note", &self.base.name)?;
        let voucher = Voucher {
            doctype: "Delivery Note",
            name: &self.base.name,
            company: s(&self.company),
            posting_date: self.posting_date,
            subtype: None,
            remarks: None,
            is_opening: None,
        };
        let lines: Vec<Line<'_>> = self
            .items
            .iter()
            .map(|r| Line {
                detail: &r.base.name,
                item_code: s(&r.item_code),
                expense_account: set(&r.expense_account),
                cost_center: set(&r.cost_center),
                project: set(&r.project),
            })
            .collect();
        let gl_map = stock_gl_map(ctx, &voucher, &lines, &posted)?;
        make_gl_entries(ctx, gl_map, PostingOptions::default())
    }
}

impl Controller for DeliveryNote {
    fn ignore_linked_doctypes(&self) -> &[&str] {
        &["GL Entry", "Stock Ledger Entry", "Repost Item Valuation"]
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.items.iter().any(|r| set(&r.against_sales_invoice).is_some()) {
            return throw("Linking to Sales Invoice is not supported yet");
        }
        let company = prepare!(self, ctx, customer, "Customer", "Delivery Note");
        if set(&self.selling_price_list).is_none() && ctx.registry.has("Selling Settings") {
            let list = single::get_value(ctx, "Selling Settings", "selling_price_list")?;
            self.selling_price_list = list.as_str().filter(|v| !v.is_empty()).map(str::to_string);
        }
        let items = rows!(self, ctx, company);
        let expense = text(&company, "default_expense_account").to_string();
        for row in &mut self.items {
            if set(&row.expense_account).is_none() && !expense.is_empty() {
                row.expense_account = Some(expense.clone());
            }
        }
        let result = totals(
            ctx,
            "Delivery Note",
            s(&self.currency),
            text(&company, "default_currency"),
            float(self.conversion_rate),
            items,
        )?;
        apply_totals!(self, result);
        let header = (s(&self.company), s(&self.currency), s(&self.customer));
        validate(ctx, header, &to_rows(&self.items)?, &[DN_SO])?;
        self.status = status_of(self.base.docstatus);
        Ok(())
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let entries = self.entries(ctx)?;
        let revalued = make_sl_entries(ctx, entries, false)?;
        repost(ctx, &revalued)?;
        self.apply_outgoing_rates(ctx)?;
        self.post_gl(ctx)?;
        apply(ctx, &self.base.name, true, &to_rows(&self.items)?, &[DN_SO])
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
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
        apply(ctx, &self.base.name, false, &to_rows(&self.items)?, &[DN_SO])
    }
}
