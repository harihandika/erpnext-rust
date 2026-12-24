//! Sumber grafik dashboard "Account Balance Timeline" (`account_balance_timeline.py`).
//!
//! Belum: label mengikuti format tanggal pengguna dan hari pertama minggu dari System Settings (dipakai Minggu).

use frappe_core::meta::chrono::{Datelike, Days, Months, NaiveDate};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::method::Method;
use frappe_core::store::Row;
use frappe_core::{Ctx, Perm, Registry, Result};

use crate::common::{float, json as number, object_arg, require, row_of, text, throw};

fn parse(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value.get(..10)?, "%Y-%m-%d").ok()
}

/// `get_period_ending`: hari terakhir periode yang memuat `date`.
pub fn period_ending(date: NaiveDate, grain: &str) -> NaiveDate {
    let month_end = |d: NaiveDate| {
        d.with_day(1)
            .and_then(|first| first.checked_add_months(Months::new(1)))
            .and_then(|next| next.pred_opt())
            .unwrap_or(d)
    };
    match grain {
        "Weekly" => {
            let left = 6 - date.weekday().num_days_from_sunday();
            date.checked_add_days(Days::new(u64::from(left))).unwrap_or(date)
        }
        "Monthly" => month_end(date),
        "Quarterly" => {
            let last = date.month0() / 3 * 3 + 3;
            date.with_day(1)
                .and_then(|d| d.with_month(last))
                .map_or(date, month_end)
        }
        "Yearly" => NaiveDate::from_ymd_opt(date.year(), 12, 31).unwrap_or(date),
        _ => date,
    }
}

/// `get_dates_from_timegrain`.
pub fn dates(from: NaiveDate, to: NaiveDate, grain: &str) -> Vec<NaiveDate> {
    let mut out = vec![period_ending(from, grain)];
    let mut last = out[0];
    while last < to {
        let step = match grain {
            "Weekly" => last.checked_add_days(Days::new(7)),
            "Monthly" => last.checked_add_months(Months::new(1)),
            "Quarterly" => last.checked_add_months(Months::new(3)),
            "Yearly" => last.checked_add_months(Months::new(12)),
            _ => last.succ_opt(),
        };
        let Some(next) = step else { break };
        last = period_ending(next, grain);
        out.push(last);
    }
    out
}

/// Akun dan seluruh turunannya.
fn with_descendants(ctx: &mut Ctx<'_>, account: &str) -> Result<Vec<String>> {
    let mut out = vec![account.to_string()];
    let mut next = 0;
    while next < out.len() {
        let filters = [("parent_account", Value::from(out[next].as_str()))];
        for child in ctx.store.find("Account", &filters)? {
            let name = text(&child, "name").to_string();
            if !out.contains(&name) {
                out.push(name);
            }
        }
        next += 1;
    }
    Ok(out)
}

fn timeline(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let name = text(args, "chart_name");
    let chart = if name.is_empty() {
        object_arg(args, "chart")?
    } else {
        require(ctx, "Dashboard Chart", Perm::Read, name)?;
        row_of(ctx, "Dashboard Chart", name)?
    };
    let mut filters = object_arg(args, "filters")?;
    if filters.is_empty() {
        let stored = text(&chart, "filters_json");
        if !stored.is_empty() {
            filters = serde_json::from_str(stored)?;
        }
    }
    let (account, company) = (text(&filters, "account"), text(&filters, "company"));
    if company.is_empty() {
        return throw("Choose a company in this chart's filters to see its bank balance.");
    }
    if account.is_empty() {
        return throw(format!(
            "Choose a bank account in this chart's filters, or set a default bank account on {company}, to see its balance."
        ));
    }
    require(ctx, "Account", Perm::Read, account)?;
    let grain = text(&chart, "time_interval");
    let span = text(&chart, "timespan");
    let custom = span == "Select Date Range";
    let pick = |key: &str| {
        let own = if custom { &chart } else { args };
        parse(text(own, key))
    };
    let to = pick("to_date").unwrap_or_else(|| ctx.now().date());
    let months = match span {
        "Last Quarter" => 3,
        "Last Month" => 1,
        "Last Week" => 0,
        _ => 12,
    };
    let from = pick("from_date").unwrap_or_else(|| {
        if span == "Last Week" {
            to.checked_sub_days(Days::new(7)).unwrap_or(to)
        } else {
            to.checked_sub_months(Months::new(months)).unwrap_or(to)
        }
    });
    let points = dates(from, to, grain);
    let root = text(&row_of(ctx, "Account", account)?, "root_type").to_string();
    let limit = period_ending(to, grain);
    let mut values = vec![0.0; points.len()];
    for child in with_descendants(ctx, account)? {
        let filters = [
            ("account", Value::from(child.as_str())),
            ("is_cancelled", Value::from(0)),
        ];
        for entry in ctx.store.find("GL Entry", &filters)? {
            let Some(date) = parse(text(&entry, "posting_date")) else {
                continue;
            };
            if date >= limit || text(&entry, "voucher_type") == "Period Closing Voucher" {
                continue;
            }
            let Some(i) = points.iter().position(|p| date <= *p) else {
                continue;
            };
            let value = |key: &str| entry.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)));
            values[i] += value("debit") - value("credit");
        }
    }
    if !matches!(root.as_str(), "Asset" | "Expense") {
        values.iter_mut().for_each(|v| *v = -*v);
    }
    // akun neraca ditampilkan kumulatif
    if matches!(root.as_str(), "Asset" | "Liability" | "Equity") {
        for i in 1..values.len() {
            values[i] += values[i - 1];
        }
    }
    Ok(json!({
        "labels": points.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "datasets": [{"name": account, "values": values.into_iter().map(number).collect::<Vec<_>>()}],
    }))
}

pub fn register(reg: &mut Registry) {
    reg.whitelist(
        "erpnext.accounts.dashboard_chart_source.account_balance_timeline.account_balance_timeline.get",
        Method::new(|ctx: &mut Ctx<'_>, args: Row| timeline(ctx, &args)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn periods_end_on_their_last_day() {
        let day = |v: &str| parse(v).unwrap_or_default();
        assert_eq!(period_ending(day("2026-02-10"), "Monthly"), day("2026-02-28"));
        assert_eq!(period_ending(day("2026-05-10"), "Quarterly"), day("2026-06-30"));
        // 2026-03-04 hari Rabu, minggu berakhir Sabtu
        assert_eq!(period_ending(day("2026-03-04"), "Weekly"), day("2026-03-07"));
        assert_eq!(dates(day("2026-01-15"), day("2026-03-01"), "Monthly").len(), 3);
    }
}
