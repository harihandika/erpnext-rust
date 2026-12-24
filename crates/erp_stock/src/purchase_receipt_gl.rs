//! GL perpetual inventory Purchase Receipt. Port `purchase_receipt/services/gl_composer.py`
//! (`PurchaseReceiptGLComposer`): persediaan lawan Stock Received But Not Billed, pajak valuasi yang
//! dikapitalisasi, selisih pembulatan, dan beban pembelian (`book_stock_expense_gl_entries`).
//!
//! Biaya Landed Cost Voucher dikreditkan ke akun bebannya.
//!
//! Belum: aset tetap, barang ditolak, subkontrak, akuntansi provisional, selisih
//! kurs terhadap Purchase Invoice, dan pajak valuasi yang dibagi menurut rincian per item (ditolak saat validasi).

use erp_accounts_core::GlEntry;
use erp_accounts_core::controllers::get_fiscal_year;
use erp_accounts_core::general_ledger::{Posting, process_gl_map};
use erp_stock_core::balance::ValuationMethod;
use erp_stock_core::ledger::valuation_method;
use erp_transactions::get_item_details::Defaults;
use erp_transactions::stock_gl::{self, get_inventory_account, get_inventory_account_map};
use erp_transactions::value::{
    date, document, float, precision, record, round, rows, set, setting_flag, text,
};
use frappe_core::meta::serde_json::Value;
use frappe_core::num::flt;
use frappe_core::{Ctx, Error, Result};

use crate::common::{decimal, throw};
use crate::{landed_cost, standard_cost};

const DOCTYPE: &str = "Purchase Receipt";

/// Penyusun baris GL satu voucher.
pub(crate) struct Builder<'a> {
    doc: &'a Value,
    voucher_type: &'static str,
    company_currency: String,
    fiscal_year: String,
    pub(crate) out: Vec<Posting>,
}

/// Satu baris GL: `debit` positif mendebit, negatif mengkredit (dibalik oleh `process_gl_map`).
pub(crate) struct Line<'a> {
    pub(crate) account: &'a str,
    pub(crate) against: &'a str,
    pub(crate) cost_center: Option<&'a str>,
    pub(crate) project: Option<&'a str>,
    pub(crate) debit: f64,
    pub(crate) credit: f64,
    /// `debit_in_account_currency` / `credit_in_account_currency` eksplisit dari Python.
    pub(crate) in_account: Option<(f64, f64)>,
    pub(crate) remarks: Option<String>,
}

impl<'a> Builder<'a> {
    pub(crate) fn new(ctx: &mut Ctx<'_>, doc: &'a Value, voucher_type: &'static str) -> Result<Builder<'a>> {
        let company_name = text(doc, "company").to_string();
        let Some(company) = record(ctx, "Company", &company_name)? else {
            return Err(Error::not_found("Company", company_name));
        };
        let posting_date = date(doc, "posting_date").unwrap_or_else(|| ctx.now().date());
        Ok(Builder {
            doc,
            voucher_type,
            company_currency: text(&company, "default_currency").to_string(),
            fiscal_year: get_fiscal_year(ctx, posting_date, Some(&company_name))?.0,
            out: Vec::new(),
        })
    }

    pub(crate) fn add(&mut self, ctx: &mut Ctx<'_>, line: &Line<'_>) -> Result<()> {
        let doc = self.doc;
        let account_currency = record(ctx, "Account", line.account)?
            .map_or_else(String::new, |a| text(&a, "account_currency").to_string());
        let rate = match float(doc, "conversion_rate") {
            r if r != 0.0 => r,
            _ => 1.0,
        };
        let convert = |value: f64| {
            if account_currency.is_empty() || account_currency == self.company_currency {
                value
            } else {
                round(ctx, value / rate, 2)
            }
        };
        let (debit_in_account, credit_in_account) = line
            .in_account
            .unwrap_or_else(|| (convert(line.debit), convert(line.credit)));
        let currency = set(doc, "currency").unwrap_or(&self.company_currency).to_string();
        let same = currency == account_currency;
        let in_transaction = |in_account: f64, base: f64| if same { in_account } else { base / rate };
        let remarks = line
            .remarks
            .clone()
            .or_else(|| set(doc, "remarks").map(str::to_string))
            .unwrap_or_else(|| "Accounting Entry for Stock".into());
        let owned = |key: &str| set(doc, key).map(str::to_string);
        self.out.push(
            GlEntry {
                company: owned("company"),
                posting_date: date(doc, "posting_date"),
                fiscal_year: Some(self.fiscal_year.clone()),
                voucher_type: Some(self.voucher_type.into()),
                voucher_no: owned("name"),
                voucher_subtype: Some(if self.voucher_type == DOCTYPE {
                    DOCTYPE.into()
                } else {
                    stock_gl::get_voucher_subtype(self.voucher_type, doc)
                }),
                account: Some(line.account.into()),
                against: Some(line.against.into()),
                cost_center: line.cost_center.map(str::to_string),
                project: line.project.map(str::to_string).or_else(|| owned("project")),
                remarks: Some(remarks),
                is_opening: Some(set(doc, "is_opening").unwrap_or("No").into()),
                account_currency: Some(account_currency.clone()),
                debit: decimal(line.debit),
                credit: decimal(line.credit),
                debit_in_account_currency: decimal(debit_in_account),
                credit_in_account_currency: decimal(credit_in_account),
                transaction_currency: Some(currency),
                transaction_exchange_rate: decimal(rate),
                debit_in_transaction_currency: decimal(in_transaction(debit_in_account, line.debit)),
                credit_in_transaction_currency: decimal(in_transaction(credit_in_account, line.credit)),
                ..GlEntry::default()
            }
            .into(),
        );
        Ok(())
    }
}

/// `stock_value_difference` per (baris, gudang) voucher.
fn differences(ctx: &mut Ctx<'_>, name: &str, detail: &str, warehouse: &str) -> Result<f64> {
    let filters = [
        ("voucher_type", Value::from(DOCTYPE)),
        ("voucher_no", Value::from(name)),
        ("voucher_detail_no", Value::from(detail)),
        ("warehouse", Value::from(warehouse)),
        ("is_cancelled", Value::from(0)),
    ];
    let mut total = 0.0;
    for row in ctx.store.find("Stock Ledger Entry", &filters)? {
        let value = row
            .get("stock_value_difference")
            .map_or_else(Default::default, flt);
        total += crate::common::float(value);
    }
    Ok(total)
}

fn is_valuation_tax(tax: &Value) -> bool {
    matches!(text(tax, "category"), "Valuation" | "Valuation and Total")
}

/// `get_capitalized_valuation_tax`: bagian tiap pajak valuasi yang masuk nilai stok.
fn capitalized_tax(ctx: &mut Ctx<'_>, doc: &Value, stock: &[bool]) -> Result<Vec<(usize, f64)>> {
    let mut out = Vec::new();
    let items = rows(doc, "items");
    for (i, tax) in rows(doc, "taxes").iter().enumerate() {
        if !is_valuation_tax(tax) {
            continue;
        }
        let sign = if text(tax, "add_deduct_tax") == "Deduct" {
            -1.0
        } else {
            1.0
        };
        let mut amount = float(tax, "base_tax_amount_after_discount_amount") * sign;
        if amount == 0.0 {
            continue;
        }
        if text(tax, "charge_type") == "Actual"
            && !erp_transactions::value::flag(tax, "allocate_full_amount_to_stock_items")
        {
            // `_spread_charge_over_items`: dibagi ke semua item menurut nilai bersih; hanya bagian item stok
            let mut basis: Vec<f64> = items.iter().map(|d| float(d, "base_net_amount")).collect();
            if basis.iter().sum::<f64>() == 0.0 {
                basis = items.iter().map(|d| float(d, "qty")).collect();
            }
            let total: f64 = basis.iter().sum();
            if total != 0.0 {
                let p = precision(ctx, "Purchase Receipt Item", "item_tax_amount");
                let shared: Vec<usize> = (0..basis.len()).filter(|i| basis[*i] != 0.0).collect();
                let mut remaining = amount;
                let mut capitalized = 0.0;
                for (n, i) in shared.iter().enumerate() {
                    let charge = if n + 1 == shared.len() {
                        round(ctx, remaining, p)
                    } else {
                        round(ctx, basis[*i] / total * amount, p)
                    };
                    remaining -= charge;
                    if stock[*i] {
                        capitalized += charge;
                    }
                }
                amount = capitalized;
            }
        }
        out.push((i, amount));
    }
    Ok(out)
}

/// `set_gl_entry_for_purchase_expense`.
fn purchase_expense(ctx: &mut Ctx<'_>, b: &mut Builder<'_>, company: &Value, stock: &[bool]) -> Result<()> {
    if !setting_flag(ctx, "Accounts Settings", "book_stock_expense_gl_entries")? {
        return Ok(());
    }
    const ACCOUNT: &str = "purchase_expense_account";
    const CONTRA: &str = "purchase_expense_contra_account";
    let doc = b.doc;
    let name = text(doc, "company").to_string();
    for (row, is_stock) in rows(doc, "items").iter().zip(stock) {
        if !*is_stock {
            continue;
        }
        let code = text(row, "item_code").to_string();
        let Some(item) = document(ctx, "Item", &code)? else {
            continue;
        };
        let defaults = Defaults::load(ctx, &item, &name)?;
        let source = [&defaults.item, &defaults.group, &defaults.brand]
            .into_iter()
            .find(|d| set(d, ACCOUNT).is_some())
            .unwrap_or(&defaults.brand);
        let pick = |field: &str| set(source, field).or_else(|| set(company, field));
        let (Some(account), Some(contra)) = (pick(ACCOUNT), pick(CONTRA)) else {
            let label = if pick(ACCOUNT).is_none() {
                "Purchase Expense Account"
            } else {
                "Purchase Expense Contra Account"
            };
            return throw(format!(
                "Please set <strong>{label}</strong> in Company {name} or in the Item Defaults of Item {code}"
            ));
        };
        let p = precision(ctx, "Purchase Receipt Item", "base_amount");
        let amount = round(
            ctx,
            float(row, "valuation_rate") * float(row, "stock_qty") - float(row, "landed_cost_voucher_amount"),
            p,
        );
        if amount == 0.0 {
            continue;
        }
        let line = Line {
            account,
            against: contra,
            cost_center: set(row, "cost_center"),
            project: set(row, "project"),
            debit: amount,
            credit: 0.0,
            in_account: None,
            remarks: Some(format!("Purchase Expense for Item {code}")),
        };
        b.add(ctx, &line)?;
        let line = Line {
            account: contra,
            against: account,
            debit: -amount,
            ..line
        };
        b.add(ctx, &line)?;
    }
    Ok(())
}

/// `ProvisionalAccountingService.add_provisional_gl_entry`: beban didebit lawan akun sementara sampai ditagih.
fn provisional_entry(ctx: &mut Ctx<'_>, b: &mut Builder<'_>, row: &Value) -> Result<()> {
    let Some(account) = set(row, "provisional_expense_account") else {
        return Ok(());
    };
    if erp_transactions::value::flag(row, "is_fixed_asset") {
        return Ok(());
    }
    let Some(expense) = set(row, "expense_account") else {
        return throw(format!(
            "Row #{}: Expense Account is required for Item {}",
            text_or_number(row, "idx"),
            text(row, "item_code")
        ));
    };
    let amount = float(row, "base_amount");
    let remarks = set(b.doc, "remarks").unwrap_or("Accounting Entry for Service");
    let line = Line {
        account,
        against: expense,
        cost_center: set(row, "cost_center"),
        project: set(row, "project"),
        debit: 0.0,
        credit: amount,
        in_account: None,
        remarks: Some(remarks.to_string()),
    };
    b.add(ctx, &line)?;
    let line = Line {
        account: expense,
        against: account,
        debit: amount,
        credit: 0.0,
        ..line
    };
    b.add(ctx, &line)
}

/// `PurchaseReceiptGLComposer.compose`. `doc` adalah Purchase Receipt tersubmit dalam bentuk JSON.
pub(crate) fn compose(ctx: &mut Ctx<'_>, doc: &Value) -> Result<Vec<Posting>> {
    let company_name = text(doc, "company").to_string();
    let Some(company) = record(ctx, "Company", &company_name)? else {
        return Err(Error::not_found("Company", company_name));
    };
    let mut b = Builder::new(ctx, doc, DOCTYPE)?;
    let name = text(doc, "name").to_string();
    let mut accounts = get_inventory_account_map(ctx, doc)?;
    let mut stock = Vec::new();
    for row in rows(doc, "items") {
        stock.push(
            record(ctx, "Item", text(row, "item_code"))?
                .is_some_and(|i| erp_transactions::value::flag(&i, "is_stock_item")),
        );
    }
    let landed = landed_cost::account_wise_charges(ctx, &name)?;
    let perpetual = erp_transactions::value::flag(&company, "enable_perpetual_inventory");
    let provisional =
        erp_transactions::value::flag(&company, "enable_provisional_accounting_for_non_stock_items");
    for (row, is_stock) in rows(doc, "items").iter().zip(&stock) {
        let detail = text(row, "name");
        if provisional && !*is_stock && float(row, "qty") != 0.0 {
            provisional_entry(ctx, &mut b, row)?;
        }
        if !perpetual {
            continue;
        }
        let difference = if *is_stock {
            differences(ctx, &name, detail, text(row, "warehouse"))?
        } else {
            0.0
        };
        if !*is_stock
            || float(row, "qty") == 0.0
            || (float(row, "valuation_rate") == 0.0 && difference == 0.0)
        {
            continue;
        }
        let Some(rbnb) = set(&company, "stock_received_but_not_billed") else {
            return throw(format!(
                "Please set Stock Received But Not Billed account in Company {company_name}"
            ));
        };
        let Some(inventory) = get_inventory_account(ctx, doc, row, &mut accounts, "warehouse")? else {
            continue;
        };
        let cost_center = set(row, "cost_center");
        let project = set(row, "project");
        let line = |account, against, debit| Line {
            account,
            against,
            cost_center,
            project,
            debit,
            credit: 0.0,
            in_account: None,
            remarks: None,
        };
        // transfer internal: lawannya persediaan gudang asal, senilai stok yang keluar
        let source = match set(row, "from_warehouse") {
            Some(from) => {
                let Some(account) = get_inventory_account(ctx, doc, row, &mut accounts, "from_warehouse")?
                    .map(|a| a.account)
                    .filter(|a| !a.is_empty())
                else {
                    return throw(format!("Please set Account in Warehouse {from}"));
                };
                Some((account, -differences(ctx, &name, detail, from)?))
            }
            None => None,
        };
        let contra = source.as_ref().map_or(rbnb, |(account, _)| account.as_str());
        b.add(ctx, &line(inventory.account.as_str(), contra, difference))?;

        let p = precision(ctx, "Purchase Receipt Item", "base_net_amount");
        let contra_currency = record(ctx, "Account", contra)?
            .map_or_else(String::new, |a| text(&a, "account_currency").to_string());
        let mut outgoing = round(ctx, float(row, "base_net_amount"), p);
        let mut credit_amount = if contra_currency.is_empty() || contra_currency == b.company_currency {
            outgoing
        } else {
            round(ctx, float(row, "net_amount"), p)
        };
        if let Some((_, sent)) = source.as_ref().filter(|_| float(row, "valuation_rate") != 0.0) {
            outgoing = round(ctx, *sent, p);
            credit_amount = outgoing;
        }
        if credit_amount != 0.0 {
            let mut entry = line(contra, inventory.account.as_str(), -outgoing);
            entry.in_account = Some((-outgoing, 0.0));
            b.add(ctx, &entry)?;
        }

        let charges = landed
            .get(detail)
            .filter(|_| float(row, "landed_cost_voucher_amount") != 0.0);
        for charge in charges.into_iter().flatten() {
            if charge.amount == 0.0 && charge.base_amount == 0.0 {
                continue;
            }
            if charge.account.is_empty() {
                return throw("Please set Landed Cost Account");
            }
            let currency = record(ctx, "Account", &charge.account)?
                .map_or_else(String::new, |a| text(&a, "account_currency").to_string());
            let credit = if charge.base_amount != 0.0 || currency != b.company_currency {
                charge.base_amount
            } else {
                charge.amount
            };
            let mut entry = line(charge.account.as_str(), inventory.account.as_str(), 0.0);
            entry.credit = credit;
            entry.in_account = Some((0.0, charge.amount));
            if !charge.cost_center.is_empty() {
                entry.cost_center = Some(charge.cost_center.as_str());
            }
            if !charge.project.is_empty() {
                entry.project = Some(charge.project.as_str());
            }
            b.add(ctx, &entry)?;
        }

        let amount_difference = float(row, "amount_difference_with_purchase_invoice");
        if amount_difference != 0.0 {
            let mut entry = line(rbnb, inventory.account.as_str(), 0.0);
            entry.credit = amount_difference;
            entry.remarks = Some("Adjustment based on Purchase Invoice rate".into());
            b.add(ctx, &entry)?;
        }

        let value = outgoing
            + float(row, "landed_cost_voucher_amount")
            + float(row, "rm_supp_cost")
            + float(row, "item_tax_amount")
            + amount_difference;
        let loss = round(ctx, value - difference, p);
        if loss != 0.0 {
            // item Standard Cost: selisih harga beli terhadap rate standar
            let item_code = text(row, "item_code");
            let variance =
                if valuation_method(ctx, item_code, &company_name)? == ValuationMethod::StandardCost {
                    Some(standard_cost::PURCHASE.account(ctx, item_code, &company_name)?)
                } else {
                    None
                };
            let account = variance
                .as_deref()
                .unwrap_or_else(|| set(&company, "default_expense_account").unwrap_or(rbnb));
            let mut entry = line(account, inventory.account.as_str(), loss);
            entry.cost_center = cost_center.or_else(|| set(&company, "cost_center"));
            b.add(ctx, &entry)?;
        }
    }

    // pajak valuasi
    let negative_expense: f64 = rows(doc, "items")
        .iter()
        .map(|d| float(d, "item_tax_amount"))
        .sum();
    for tax in rows(doc, "taxes") {
        if is_valuation_tax(tax)
            && float(tax, "base_tax_amount_after_discount_amount") != 0.0
            && set(tax, "cost_center").is_none()
        {
            return throw(format!(
                "Cost Center is required in row {} in Taxes table for type {}",
                text_or_number(tax, "idx"),
                text(tax, "category")
            ));
        }
    }
    if !perpetual {
        stock.iter_mut().for_each(|is_stock| *is_stock = false);
    }
    let capitalized = capitalized_tax(ctx, doc, &stock)?;
    if negative_expense != 0.0 && !capitalized.is_empty() {
        let against = b
            .out
            .iter()
            .filter(|p| !p.entry.debit.is_zero() && p.entry.debit.is_sign_positive())
            .filter_map(|p| p.entry.account.clone())
            .collect::<Vec<_>>()
            .join(", ");
        let total: f64 = capitalized.iter().map(|(_, a)| *a).sum();
        let mut remaining = negative_expense;
        let mut i = 1;
        for (index, amount) in &capitalized {
            if *amount == 0.0 {
                continue;
            }
            let Some(tax) = rows(doc, "taxes").get(*index) else {
                continue;
            };
            let applicable = if i == capitalized.len() {
                remaining
            } else {
                let share = negative_expense * (amount / total);
                remaining -= share;
                share
            };
            let line = Line {
                account: text(tax, "account_head"),
                against: &against,
                cost_center: set(tax, "cost_center"),
                project: set(tax, "project"),
                debit: 0.0,
                credit: applicable,
                in_account: None,
                remarks: None,
            };
            b.add(ctx, &line)?;
            i += 1;
        }
    }
    purchase_expense(ctx, &mut b, &company, &stock)?;
    process_gl_map(ctx, b.out, true)
}

fn text_or_number(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}
