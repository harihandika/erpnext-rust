//! Share Transfer (ACC-05-030). Port `accounts/doctype/share_transfer/share_transfer.py`: validasi rentang nomor
//! saham dan folio, lalu pemindahan saldo saham antar Shareholder saat submit dan cancel.
//!
//! Beda dari Python: untuk Purchase tanpa `from_folio_no`, Python memberi nomor folio ke `to_shareholder` yang
//! baru saja dikosongkan (tanpa efek); di sini hanya `to_folio_no` yang diisi.

use erp_accounts_core::{ShareBalance, Shareholder};
use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::naming::make_autoname;
use frappe_core::store::Row;
use frappe_core::{Ctx, Result};

use crate::ShareTransfer;
use crate::common::{Money, decimal, float, s, set, text, throw};

/// Simpan Shareholder dengan saldo saham yang berubah (`flags.from_share_transfer`: controller Shareholder
/// menolak perubahan saldo dari jalur lain).
fn save_balances(ctx: &mut Ctx<'_>, holder: &mut Shareholder) -> Result<()> {
    for row in &mut holder.share_balance {
        row.amount = Decimal::from(row.no_of_shares) * row.rate;
    }
    let ignore = ctx.flags.ignore_validate;
    ctx.flags.ignore_validate = true;
    let saved = document::save(ctx, holder);
    ctx.flags.ignore_validate = ignore;
    saved
}

fn folio_series(ctx: &mut Ctx<'_>) -> Result<String> {
    make_autoname(ctx, "FN.#####", &Row::new())
}

/// `get_company_shareholder`: pemegang saham milik Company, dibuat bila belum ada.
fn company_shareholder(ctx: &mut Ctx<'_>, company: &str) -> Result<Shareholder> {
    let filters = [("company", Value::from(company)), ("is_company", Value::from(1))];
    if let Some(row) = ctx.store.find(Shareholder::DOCTYPE, &filters)?.first() {
        let name = text(row, "name").to_string();
        return document::get(ctx, &name);
    }
    let mut holder: Shareholder = serde_json::from_value(json!({
        "title": company, "company": company, "is_company": 1, "naming_series": "ACC-SH-.YYYY.-",
    }))?;
    document::insert(ctx, &mut holder)?;
    Ok(holder)
}

impl ShareTransfer {
    fn entry(&self, from_no: i64, to_no: i64, rate: Decimal) -> ShareBalance {
        let shares = to_no - from_no + 1;
        ShareBalance {
            share_type: self.share_type.clone(),
            from_no,
            to_no,
            rate,
            no_of_shares: shares,
            amount: Decimal::from(shares) * rate,
            ..ShareBalance::default()
        }
    }

    fn append_shares(&self, ctx: &mut Ctx<'_>, holder: &str) -> Result<()> {
        let mut holder: Shareholder = document::get(ctx, holder)?;
        holder.share_balance.push(ShareBalance {
            no_of_shares: self.no_of_shares,
            amount: self.amount,
            ..self.entry(self.from_no, self.to_no, self.rate)
        });
        save_balances(ctx, &mut holder)
    }

    /// `remove_shares`: keluarkan rentang transfer dari saldo, memecah baris yang hanya sebagian terambil.
    fn remove_shares(&self, ctx: &mut Ctx<'_>, holder: &str) -> Result<()> {
        let mut holder: Shareholder = document::get(ctx, holder)?;
        let (from, to) = (self.from_no, self.to_no);
        let mut kept = Vec::new();
        for row in std::mem::take(&mut holder.share_balance) {
            if row.share_type != self.share_type || row.from_no > to || row.to_no < from {
                kept.push(row);
                continue;
            }
            if row.from_no < from {
                kept.push(self.entry(row.from_no, from - 1, row.rate));
            }
            if row.to_no > to {
                kept.push(self.entry(to + 1, row.to_no, row.rate));
            }
        }
        holder.share_balance = kept;
        save_balances(ctx, &mut holder)
    }

    /// `share_exists`: baris pertama yang beririsan menentukan; `(ada irisan, tercakup penuh)`.
    fn share_overlap(&self, ctx: &mut Ctx<'_>, holder: &str) -> Result<(bool, bool)> {
        let holder: Shareholder = document::get(ctx, holder)?;
        for row in &holder.share_balance {
            if row.share_type != self.share_type || row.from_no > self.to_no || row.to_no < self.from_no {
                continue;
            }
            return Ok((true, row.from_no <= self.from_no && row.to_no >= self.to_no));
        }
        Ok((false, false))
    }

    fn basic_validations(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        match s(&self.transfer_type) {
            "Purchase" => {
                self.to_shareholder = None;
                if set(&self.from_shareholder).is_none() {
                    return throw("The field From Shareholder cannot be blank");
                }
                if set(&self.from_folio_no).is_none() {
                    self.to_folio_no = Some(folio_series(ctx)?);
                }
                if set(&self.asset_account).is_none() {
                    return throw("The field Asset Account cannot be blank");
                }
            }
            "Issue" => {
                self.from_shareholder = None;
                let Some(to) = set(&self.to_shareholder).map(str::to_string) else {
                    return throw("The field To Shareholder cannot be blank");
                };
                if set(&self.to_folio_no).is_none() {
                    self.to_folio_no = Some(autoname_folio(ctx, &to)?);
                }
                if set(&self.asset_account).is_none() {
                    return throw("The field Asset Account cannot be blank");
                }
            }
            _ => {
                let (Some(_), Some(to)) = (
                    set(&self.from_shareholder),
                    set(&self.to_shareholder).map(str::to_string),
                ) else {
                    return throw("The fields From Shareholder and To Shareholder cannot be blank");
                };
                if set(&self.to_folio_no).is_none() {
                    self.to_folio_no = Some(autoname_folio(ctx, &to)?);
                }
            }
        }
        if set(&self.equity_or_liability_account).is_none() {
            return throw("The field Equity/Liability Account cannot be blank");
        }
        if set(&self.from_shareholder) == set(&self.to_shareholder) {
            return throw("The seller and the buyer cannot be the same");
        }
        if self.no_of_shares != self.to_no - self.from_no + 1 {
            return throw("The number of shares and the share numbers are inconsistent");
        }
        let money = Money::of(ctx);
        let amount = money.flt(float(self.rate * Decimal::from(self.no_of_shares)));
        if !self.amount.is_zero() && money.flt(float(self.amount)) != amount {
            return throw(
                "There are inconsistencies between the rate, no of shares and the amount calculated",
            );
        }
        self.amount = decimal(amount);
        Ok(())
    }

    fn folio_no_validation(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        for (holder, folio) in [
            (&self.from_shareholder, &self.from_folio_no),
            (&self.to_shareholder, &self.to_folio_no),
        ] {
            let Some(name) = set(holder) else { continue };
            let mut doc: Shareholder = document::get(ctx, name)?;
            if doc.company != self.company {
                return throw("The shareholder does not belong to this company");
            }
            if set(&doc.folio_no).is_none() {
                doc.folio_no = folio.clone();
                document::save(ctx, &mut doc)?;
            } else if set(&doc.folio_no) != set(folio) {
                return throw("The folio numbers are not matching");
            }
        }
        Ok(())
    }
}

/// `autoname_folio`: beri nomor folio baru ke pemegang saham.
fn autoname_folio(ctx: &mut Ctx<'_>, holder: &str) -> Result<String> {
    let mut doc: Shareholder = document::get(ctx, holder)?;
    let folio = folio_series(ctx)?;
    doc.folio_no = Some(folio.clone());
    document::save(ctx, &mut doc)?;
    Ok(folio)
}

impl Controller for ShareTransfer {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let company = s(&self.company).to_string();
        let owner = company_shareholder(ctx, &company)?.base.name;
        self.basic_validations(ctx)?;
        self.folio_no_validation(ctx)?;
        if s(&self.transfer_type) == "Issue" {
            if self.share_overlap(ctx, &owner)?.0 {
                return throw("The shares already exist");
            }
        } else {
            let from = s(&self.from_shareholder).to_string();
            if !self.share_overlap(ctx, &from)?.1 {
                return throw(format!("The shares don't exist with the {from}"));
            }
        }
        Ok(())
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let company = s(&self.company).to_string();
        let (from, to) = (
            s(&self.from_shareholder).to_string(),
            s(&self.to_shareholder).to_string(),
        );
        match s(&self.transfer_type) {
            "Issue" => {
                let mut owner = company_shareholder(ctx, &company)?;
                owner.share_balance.push(ShareBalance {
                    no_of_shares: self.no_of_shares,
                    amount: self.amount,
                    is_company: true,
                    current_state: Some("Issued".into()),
                    ..self.entry(self.from_no, self.to_no, self.rate)
                });
                save_balances(ctx, &mut owner)?;
                self.append_shares(ctx, &to)
            }
            "Purchase" => {
                self.remove_shares(ctx, &from)?;
                let owner = company_shareholder(ctx, &company)?.base.name;
                self.remove_shares(ctx, &owner)
            }
            "Transfer" => {
                self.remove_shares(ctx, &from)?;
                self.append_shares(ctx, &to)
            }
            _ => Ok(()),
        }
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let company = s(&self.company).to_string();
        let (from, to) = (
            s(&self.from_shareholder).to_string(),
            s(&self.to_shareholder).to_string(),
        );
        match s(&self.transfer_type) {
            "Issue" => {
                let owner = company_shareholder(ctx, &company)?.base.name;
                self.remove_shares(ctx, &owner)?;
                self.remove_shares(ctx, &to)
            }
            "Purchase" => {
                let owner = company_shareholder(ctx, &company)?.base.name;
                self.append_shares(ctx, &from)?;
                self.append_shares(ctx, &owner)
            }
            "Transfer" => {
                self.remove_shares(ctx, &to)?;
                self.append_shares(ctx, &from)
            }
            _ => Ok(()),
        }
    }
}
