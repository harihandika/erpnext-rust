//! Bagian POS dari Sales Invoice (`sales_invoice/services/pos.py`): isi dari POS Profile, pembayaran,
//! kembalian, write off, syarat sesi kasir, dan entri GL-nya.
//!
//! Belum: retur POS, default item dari POS Profile, field wajib POS Settings, dan permission Mode of Payment.

use erp_accounts_core::general_ledger::Posting;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::Value;
use frappe_core::{Ctx, Result, single};

use crate::SalesInvoice;
use crate::common::{Money, Side, Voucher, flag, float, row_of, s, set, text, throw};
use crate::payment_mapper::{child_rows, template_taxes};

fn owned(value: &str) -> Option<String> {
    Some(value.to_string()).filter(|v| !v.is_empty())
}

fn fill(field: &mut Option<String>, value: &str) {
    if set(field).is_none() {
        *field = owned(value);
    }
}

fn pos_setting(ctx: &mut Ctx<'_>, field: &str) -> Result<Value> {
    if !ctx.registry.has("POS Settings") {
        return Ok(Value::Null);
    }
    single::get_value(ctx, "POS Settings", field)
}

/// `get_pos_profile`: profile bawaan user di company ini, atau profile aktif pertama.
fn default_profile(ctx: &mut Ctx<'_>, company: &str) -> Result<Option<String>> {
    if !ctx.registry.has("POS Profile") {
        return Ok(None);
    }
    let filters = [("company", Value::from(company))];
    let profiles: Vec<String> = ctx
        .store
        .find("POS Profile", &filters)?
        .iter()
        .filter(|r| !flag(r, "disabled"))
        .map(|r| text(r, "name").to_string())
        .collect();
    let filters = [("user", Value::from(ctx.user.as_str()))];
    let own = ctx.store.find("POS Profile User", &filters)?;
    let default = own
        .iter()
        .filter(|r| flag(r, "default"))
        .map(|r| text(r, "parent"))
        .find(|parent| profiles.iter().any(|p| p == parent))
        .map(str::to_string);
    Ok(default.or_else(|| profiles.into_iter().next()))
}

/// `set_pos_fields(for_validate=True)`: field kosong diisi dari POS Profile.
pub(crate) fn apply_profile(ctx: &mut Ctx<'_>, invoice: &mut SalesInvoice) -> Result<()> {
    if !invoice.is_pos {
        return Ok(());
    }
    let company = s(&invoice.company).to_string();
    if set(&invoice.account_for_change_amount).is_none() {
        let row = row_of(ctx, "Company", &company)?;
        invoice.account_for_change_amount = owned(text(&row, "default_cash_account"));
    }
    if set(&invoice.pos_profile).is_none() {
        invoice.pos_profile = default_profile(ctx, &company)?;
    }
    let Some(name) = set(&invoice.pos_profile).map(str::to_string) else {
        return Ok(());
    };
    let profile = row_of(ctx, "POS Profile", &name)?;
    if profile.is_empty() {
        return throw(format!("POS Profile {name} does not exist."));
    }
    if !text(&profile, "account_for_change_amount").is_empty() {
        invoice.account_for_change_amount = owned(text(&profile, "account_for_change_amount"));
    }
    fill(&mut invoice.currency, text(&profile, "currency"));
    fill(&mut invoice.letter_head, text(&profile, "letter_head"));
    fill(&mut invoice.tc_name, text(&profile, "tc_name"));
    fill(&mut invoice.company, text(&profile, "company"));
    fill(
        &mut invoice.write_off_account,
        text(&profile, "write_off_account"),
    );
    fill(
        &mut invoice.change_adjustment_account,
        text(&profile, "change_adjustment_account"),
    );
    fill(
        &mut invoice.taxes_and_charges,
        text(&profile, "taxes_and_charges"),
    );
    fill(
        &mut invoice.write_off_cost_center,
        text(&profile, "write_off_cost_center"),
    );
    fill(
        &mut invoice.apply_discount_on,
        text(&profile, "apply_discount_on"),
    );
    fill(&mut invoice.cost_center, text(&profile, "cost_center"));

    // price list pelanggan, lalu grup pelanggan, lalu POS Profile
    let mut list = String::new();
    if ctx.registry.has("Customer") {
        let customer = row_of(ctx, "Customer", s(&invoice.customer))?;
        list = text(&customer, "default_price_list").to_string();
        let group = text(&customer, "customer_group").to_string();
        if list.is_empty() && !group.is_empty() && ctx.registry.has("Customer Group") {
            list = text(&row_of(ctx, "Customer Group", &group)?, "default_price_list").to_string();
        }
    }
    if list.is_empty() {
        list = text(&profile, "selling_price_list").to_string();
    }
    if !list.is_empty() {
        invoice.selling_price_list = Some(list);
    }
    if invoice.taxes.is_empty() {
        if let Some(template) = set(&invoice.taxes_and_charges).map(str::to_string) {
            invoice.taxes = template_taxes(ctx, "Sales Taxes and Charges", &template)?;
        }
    }
    Ok(())
}

/// Akun kas/bank dan tipe tiap baris pembayaran (`set_account_for_mode_of_payment`).
pub(crate) fn set_payment_accounts(ctx: &mut Ctx<'_>, invoice: &mut SalesInvoice) -> Result<()> {
    if !invoice.is_pos {
        return Ok(());
    }
    let company = s(&invoice.company).to_string();
    for payment in &mut invoice.payments {
        let mode = s(&payment.mode_of_payment).to_string();
        let row = row_of(ctx, "Mode of Payment", &mode)?;
        if !row.is_empty() && !flag(&row, "enabled") {
            return throw(format!("Mode of Payment {mode} is disabled."));
        }
        payment.r#type = owned(text(&row, "type"));
        let account = child_rows(ctx, "Mode of Payment Account", &mode, "accounts")?
            .iter()
            .find(|r| text(r, "company") == company)
            .map(|r| text(r, "default_account").to_string())
            .filter(|a| !a.is_empty());
        let Some(account) = account else {
            return throw(format!(
                "Please set default Cash or Bank account in Mode of Payment {mode}"
            ));
        };
        payment.account = Some(account);
    }
    Ok(())
}

/// Validasi sesudah total dihitung.
pub(crate) fn check(ctx: &mut Ctx<'_>, invoice: &mut SalesInvoice) -> Result<()> {
    if !invoice.is_pos {
        invoice.write_off_account = None;
        return check_change_adjustment(ctx, invoice);
    }
    if let Some(i) = invoice.payments.iter().position(|p| p.amount.is_sign_negative()) {
        return throw(format!("Row #{} (Payment Table): Amount must be positive", i + 1));
    }
    if invoice.payments.is_empty() && float(invoice.grand_total) > 0.0 {
        return throw("At least one mode of payment is required for POS invoice.");
    }
    if !invoice.write_off_amount.is_zero() && set(&invoice.write_off_account).is_none() {
        let company = row_of(ctx, "Company", s(&invoice.company))?;
        invoice.write_off_account = owned(text(&company, "write_off_account"));
        if set(&invoice.write_off_account).is_none() {
            return throw("Please enter Write Off Account");
        }
    }
    if !invoice.change_amount.is_zero() && set(&invoice.account_for_change_amount).is_none() {
        return throw("Please enter Account for Change Amount");
    }
    check_change_adjustment(ctx, invoice)
}

/// `validate_change_adjustment`.
fn check_change_adjustment(ctx: &mut Ctx<'_>, invoice: &mut SalesInvoice) -> Result<()> {
    if invoice.change_adjustment.is_zero() {
        invoice.base_change_adjustment = invoice.change_adjustment;
        return Ok(());
    }
    let cash = invoice
        .payments
        .iter()
        .any(|p| s(&p.r#type) == "Cash" && !p.amount.is_zero());
    if !invoice.is_pos || !cash {
        return throw("Change Adjustment can only be set on a POS invoice paid in cash.");
    }
    let total = if invoice.rounded_total.is_zero() {
        invoice.grand_total
    } else {
        invoice.rounded_total
    };
    let excess = Money::of(ctx).flt(float(invoice.paid_amount) - float(total));
    if excess <= 0.0 {
        return throw("Change Adjustment can only be set when the Paid Amount is more than the Grand Total.");
    }
    if float(invoice.change_adjustment) > excess {
        return throw(format!(
            "Change Adjustment cannot be more than {excess}, the amount paid over the Grand Total."
        ));
    }
    let Some(account) = set(&invoice.change_adjustment_account).map(str::to_string) else {
        return throw("Please set the Change Adjustment Account.");
    };
    let row = row_of(ctx, "Account", &account)?;
    if text(&row, "company") != s(&invoice.company)
        || flag(&row, "is_group")
        || text(&row, "report_type") != "Profit and Loss"
    {
        return throw(format!(
            "Change Adjustment Account {account} must be a Profit and Loss ledger account of Company {}.",
            s(&invoice.company)
        ));
    }
    if flag(&row, "disabled") {
        return throw(format!("Change Adjustment Account {account} is disabled."));
    }
    Ok(())
}

/// Syarat invoice yang dibuat dari layar POS (`validate_created_using_pos`, `validate_full_payment`).
pub(crate) fn check_session(ctx: &mut Ctx<'_>, invoice: &SalesInvoice, submitting: bool) -> Result<()> {
    if !invoice.is_created_using_pos {
        return Ok(());
    }
    let Some(profile) = set(&invoice.pos_profile).map(str::to_string) else {
        return throw("POS Profile is mandatory to mark this invoice as POS Transaction.");
    };
    if pos_setting(ctx, "invoice_type")?.as_str() == Some("POS Invoice") {
        return throw("Transactions using Sales Invoice in POS are disabled.");
    }
    check_opening_entry(
        ctx,
        &profile,
        invoice
            .set_posting_time
            .then_some((invoice.posting_date, invoice.posting_time.map(|t| t.to_string()))),
    )?;
    let partial = flag(&row_of(ctx, "POS Profile", &profile)?, "allow_partial_payment");
    let total = if invoice.rounded_total.is_zero() {
        invoice.grand_total
    } else {
        invoice.rounded_total
    };
    let paid = Money::of(ctx).flt(float(invoice.paid_amount) + float(invoice.write_off_amount));
    if submitting && !partial && paid < float(total) {
        return throw("Partial Payment in POS Transactions are not allowed.");
    }
    Ok(())
}

/// `validate_pos_opening_entry`: satu sesi terbuka yang cocok dengan tanggal posting. `manual` = tanggal dan
/// jam bila "Edit Posting Date and Time" dipakai.
pub(crate) fn check_opening_entry(
    ctx: &mut Ctx<'_>,
    profile: &str,
    manual: Option<(Option<NaiveDate>, Option<String>)>,
) -> Result<()> {
    let filters = [
        ("pos_profile", Value::from(profile)),
        ("status", Value::from("Open")),
    ];
    let open = if ctx.registry.has("POS Opening Entry") {
        ctx.store.find("POS Opening Entry", &filters)?
    } else {
        Vec::new()
    };
    let [entry] = open.as_slice() else {
        if open.is_empty() {
            return throw(format!(
                "No open POS Opening Entry found for POS Profile {profile}."
            ));
        }
        return throw(format!(
            "POS Profile - {profile} has multiple open POS Opening Entries. Please close or cancel the existing entries before proceeding."
        ));
    };
    let start = text(entry, "period_start_date");
    let start_day = start.get(..10).unwrap_or(start);
    let today = ctx.now().date().to_string();
    if let Some((date, time)) = manual {
        let day = date.map_or_else(|| today.clone(), |d| d.to_string());
        let time = time.unwrap_or_else(|| "00:00:00".into());
        let posting = format!("{day} {}", time.get(..8).unwrap_or(&time));
        if day != start_day || posting.as_str() < start.get(..19).unwrap_or(start) {
            return throw(format!(
                "Posting date and time must be on the same day as, and at or after, the start of POS Opening Entry {}: {start}.",
                text(entry, "name")
            ));
        }
        if day < today {
            return Ok(());
        }
    }
    if start_day != today {
        return throw(format!(
            "POS Opening Entry - {} is outdated. Please close the POS and create a new POS Opening Entry.",
            text(entry, "name")
        ));
    }
    Ok(())
}

/// Entri GL pembayaran, kembalian, write off, dan change adjustment (`gl_composer.py`).
pub(crate) fn postings(
    ctx: &mut Ctx<'_>,
    invoice: &SalesInvoice,
    voucher: &Voucher<'_>,
    company_currency: &str,
    gl_map: &mut Vec<Posting>,
) -> Result<()> {
    if !invoice.is_pos {
        return Ok(());
    }
    let money = Money::of(ctx);
    let company = row_of(ctx, "Company", voucher.company)?;
    let currency = s(&invoice.currency).to_string();
    let transaction = (currency.as_str(), float(invoice.conversion_rate));
    let customer = s(&invoice.customer).to_string();
    let receivable = s(&invoice.debit_to).to_string();
    let party_currency = s(&invoice.party_account_currency).to_string();
    let account_currency = |ctx: &mut Ctx<'_>, account: &str| -> Result<String> {
        let row = row_of(ctx, "Account", account)?;
        Ok(match text(&row, "account_currency") {
            "" => company_currency.to_string(),
            c => c.to_string(),
        })
    };
    let pick = |own: &str, base: f64, amount: f64| if own == company_currency { base } else { amount };
    let cost_center = set(&invoice.cost_center).map(str::to_string);

    // sepasang entri: `amount` keluar dari piutang pelanggan (positif) atau kembali ke sana (negatif)
    let mut pair = |ctx: &mut Ctx<'_>,
                    other: &str,
                    (base, amount, transaction_amount): (f64, f64, f64),
                    other_center: Option<String>|
     -> Result<()> {
        let mut entry = voucher.entry(
            ctx,
            &Side {
                account: &receivable,
                against: other,
                account_currency: &party_currency,
                base: -base,
                in_account: -pick(&party_currency, base, amount),
                in_transaction: -transaction_amount,
            },
            transaction,
        )?;
        entry.party_type = Some("Customer".into());
        entry.party = Some(customer.clone());
        entry.against_voucher = Some(voucher.name.to_string());
        entry.against_voucher_type = Some("Sales Invoice".into());
        entry.cost_center.clone_from(&cost_center);
        gl_map.push(entry.into());
        let own = account_currency(ctx, other)?;
        let mut entry = voucher.entry(
            ctx,
            &Side {
                account: other,
                against: &customer,
                account_currency: &own,
                base,
                in_account: pick(&own, base, amount),
                in_transaction: transaction_amount,
            },
            transaction,
        )?;
        entry.cost_center = other_center.or_else(|| cost_center.clone());
        gl_map.push(entry.into());
        Ok(())
    };

    let change_account = set(&invoice.account_for_change_amount).map(str::to_string);
    // kembalian dikurangkan dari baris pembayaran pada akun kembalian, kecuali diposting terpisah
    let netted = if frappe_core::num::cint(&pos_setting(ctx, "post_change_gl_entries")?, 0) != 0 {
        None
    } else {
        invoice
            .payments
            .iter()
            .position(|p| set(&p.account) == change_account.as_deref())
    };
    for (i, payment) in invoice.payments.iter().enumerate() {
        let mut base = float(payment.base_amount);
        if Some(i) == netted {
            base = money.flt(base - float(invoice.base_change_amount));
        }
        if base == 0.0 {
            continue;
        }
        let amount = float(payment.amount);
        pair(ctx, s(&payment.account), (base, amount, amount), None)?;
    }
    if netted.is_none() && !invoice.change_amount.is_zero() {
        let Some(account) = change_account.as_deref() else {
            return throw("Please set Account for Change Amount");
        };
        let (base, amount) = (float(invoice.base_change_amount), float(invoice.change_amount));
        pair(ctx, account, (-base, -amount, -amount), None)?;
    }
    if !invoice.change_adjustment.is_zero() {
        if let Some(account) = set(&invoice.change_adjustment_account) {
            let (base, amount) = (
                float(invoice.base_change_adjustment),
                float(invoice.change_adjustment),
            );
            let center = cost_center
                .clone()
                .or_else(|| owned(text(&company, "cost_center")));
            pair(ctx, account, (-base, -amount, -amount), center)?;
        }
    }
    if !invoice.write_off_amount.is_zero() {
        if let Some(account) = set(&invoice.write_off_account) {
            let (base, amount) = (
                money.flt(float(invoice.base_write_off_amount)),
                money.flt(float(invoice.write_off_amount)),
            );
            let center = cost_center
                .clone()
                .or_else(|| set(&invoice.write_off_cost_center).map(str::to_string))
                .or_else(|| owned(text(&company, "cost_center")));
            pair(ctx, account, (base, amount, amount), center)?;
        }
    }
    Ok(())
}
