//! Fungsi whitelist `/api/method` mesin transaksi (TRX-09).
//!
//! | Method (path Python) | Argumen | Balasan |
//! |---|---|---|
//! | [`GET_ROUNDING_TAX_SETTINGS`] | tidak ada | `0`/`1` (`Accounts Settings.round_row_wise_tax`) |
//! | [`GET_ROUND_OFF_APPLICABLE_ACCOUNTS`] | `company`, `account_list`, `doc` | `null` (hanya diisi override regional; ERPNext tidak punya) |
//! | [`GET_PERIOD_DATE_RANGES`] | `period` (`Monthly`, `Quarterly`, `Half-Yearly`, `Yearly`), `fiscal_year` | `[[mulai, akhir], ...]` tanggal `YYYY-MM-DD` |
//!
//! Semuanya butuh login (bukan `allow_guest`), tanpa cek permission tambahan, sama seperti Python. Beda dengan
//! Python: `get_period_date_ranges` dengan `year_start_date` tanpa `year_end_date` di Python gagal
//! `UnboundLocalError`; di sini ditolak sebagai error validasi.

use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::Value;
use frappe_core::method::Method;
use frappe_core::{Ctx, Error, Registry, Result};

use crate::value::{date, record, setting_int, throw};

/// Path Python `get_rounding_tax_settings`.
pub const GET_ROUNDING_TAX_SETTINGS: &str = "erpnext.controllers.taxes_and_totals.get_rounding_tax_settings";
/// Path Python `get_round_off_applicable_accounts`.
pub const GET_ROUND_OFF_APPLICABLE_ACCOUNTS: &str =
    "erpnext.controllers.taxes_and_totals.get_round_off_applicable_accounts";
/// Path Python `get_period_date_ranges`.
pub const GET_PERIOD_DATE_RANGES: &str = "erpnext.controllers.trends.get_period_date_ranges";

/// Argumen tanpa isi.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct NoArgs {}

/// Argumen `get_round_off_applicable_accounts`.
#[derive(Debug, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct RoundOffAccounts {
    /// Company transaksi.
    pub company: String,
    /// Akun pajak dokumen (tidak dipakai tanpa override regional).
    pub account_list: Value,
    /// Dokumen (tidak dipakai tanpa override regional).
    #[serde(default)]
    pub doc: Option<Value>,
}

/// Argumen `get_period_date_ranges`.
#[derive(Debug, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct PeriodDateRanges {
    /// Panjang periode.
    pub period: String,
    /// Tahun buku.
    #[serde(default)]
    pub fiscal_year: Option<String>,
    /// Tanggal mulai tanpa tahun buku (tidak didukung, lihat dokumentasi modul).
    #[serde(default)]
    pub year_start_date: Option<String>,
}

/// `get_rounding_tax_settings`.
pub fn get_rounding_tax_settings(ctx: &mut Ctx<'_>, _args: NoArgs) -> Result<i64> {
    setting_int(ctx, "Accounts Settings", "round_row_wise_tax")
}

/// `get_round_off_applicable_accounts` tanpa override regional.
pub fn get_round_off_applicable_accounts(_ctx: &mut Ctx<'_>, _args: RoundOffAccounts) -> Result<Value> {
    Ok(Value::Null)
}

/// `get_period_date_ranges`: tahun buku dipotong menjadi periode; periode terakhir berhenti di akhir tahun.
pub fn get_period_date_ranges(ctx: &mut Ctx<'_>, args: PeriodDateRanges) -> Result<Vec<[String; 2]>> {
    if args.year_start_date.is_some_and(|d| !d.is_empty()) {
        return throw("year_start_date needs a fiscal_year to determine the year end");
    }
    let months = match args.period.as_str() {
        "Monthly" => 1,
        "Quarterly" => 3,
        "Half-Yearly" => 6,
        "Yearly" => 12,
        other => return throw(format!("Invalid period: {other}")),
    };
    let name = args.fiscal_year.unwrap_or_default();
    let year = record(ctx, "Fiscal Year", &name)?;
    let (Some(mut start), Some(end)) = (
        year.as_ref().and_then(|y| date(y, "year_start_date")),
        year.as_ref().and_then(|y| date(y, "year_end_date")),
    ) else {
        return Err(Error::not_found("Fiscal Year", name));
    };
    let mut ranges = Vec::new();
    for _ in (1..13).step_by(months as usize) {
        let period_end =
            frappe_core::dates::add_days(frappe_core::dates::add_months(start, months), -1).min(end);
        ranges.push([
            frappe_core::dates::iso(start),
            frappe_core::dates::iso(period_end),
        ]);
        if period_end == end {
            break;
        }
        start = frappe_core::dates::add_days(period_end, 1);
    }
    Ok(ranges)
}

/// Mendaftarkan fungsi whitelist. Seperti job terjadwal, fungsi hanya didaftarkan bila DocType yang dibacanya
/// dilayani Rust, supaya permintaannya tidak diambil alih dari Python.
pub fn register(reg: &mut Registry) -> &mut Registry {
    if reg.has("Accounts Settings") {
        reg.whitelist(GET_ROUNDING_TAX_SETTINGS, Method::new(get_rounding_tax_settings));
        reg.whitelist(
            GET_ROUND_OFF_APPLICABLE_ACCOUNTS,
            Method::new(get_round_off_applicable_accounts),
        );
    }
    if reg.has("Fiscal Year") {
        reg.whitelist(GET_PERIOD_DATE_RANGES, Method::new(get_period_date_ranges));
    }
    reg
}
