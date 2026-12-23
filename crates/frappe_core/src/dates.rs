//! Tanggal gaya Frappe: `getdate`, `add_days`, `add_months`, `get_first_day`, `get_last_day`, `date_diff`.
//!
//! Port dari `frappe/utils/data.py`. `add_months` mengikuti `dateutil.relativedelta`: tanggal yang tidak ada di
//! bulan tujuan dipotong ke hari terakhir bulan itu (31 Jan + 1 bulan = 28/29 Feb).

use frappe_meta::chrono::{Datelike, Days, Months, NaiveDate};
use frappe_meta::serde_json::Value;

/// `getdate(value)` untuk teks `YYYY-MM-DD` (bagian waktu `YYYY-MM-DD HH:MM:SS` diabaikan); `None` bila kosong
/// atau tidak bisa dibaca.
pub fn getdate(value: &Value) -> Option<NaiveDate> {
    let text = value.as_str()?.trim();
    NaiveDate::parse_from_str(text.get(..10)?, "%Y-%m-%d").ok()
}

/// `add_days(date, days)`; `days` boleh negatif.
pub fn add_days(date: NaiveDate, days: i64) -> NaiveDate {
    let step = Days::new(days.unsigned_abs());
    let out = if days < 0 {
        date.checked_sub_days(step)
    } else {
        date.checked_add_days(step)
    };
    out.unwrap_or(date)
}

/// `add_months(date, months)`; `months` boleh negatif.
pub fn add_months(date: NaiveDate, months: i64) -> NaiveDate {
    let step = Months::new(u32::try_from(months.unsigned_abs()).unwrap_or(u32::MAX));
    let out = if months < 0 {
        date.checked_sub_months(step)
    } else {
        date.checked_add_months(step)
    };
    out.unwrap_or(date)
}

/// `get_first_day(date)`: tanggal 1 bulan yang sama.
pub fn get_first_day(date: NaiveDate) -> NaiveDate {
    date.with_day(1).unwrap_or(date)
}

/// `get_last_day(date)`: hari terakhir bulan yang sama.
pub fn get_last_day(date: NaiveDate) -> NaiveDate {
    add_days(add_months(get_first_day(date), 1), -1)
}

/// `date_diff(end, start)` dalam hari.
pub fn date_diff(end: NaiveDate, start: NaiveDate) -> i64 {
    (end - start).num_days()
}

/// Tanggal dalam format ISO `YYYY-MM-DD` (bentuk yang disimpan Frappe).
pub fn iso(date: NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

/// `formatdate(date)` dengan format bawaan System Settings `dd-mm-yyyy`.
pub fn formatdate(date: NaiveDate) -> String {
    date.format("%d-%m-%Y").to_string()
}

#[cfg(test)]
mod tests {
    use frappe_meta::serde_json::json;

    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap_or_default()
    }

    #[test]
    fn relativedelta_months_clip_to_month_end() {
        assert_eq!(add_months(d(2026, 1, 31), 1), d(2026, 2, 28));
        assert_eq!(add_months(d(2028, 1, 31), 1), d(2028, 2, 29));
        assert_eq!(add_months(d(2026, 3, 31), -1), d(2026, 2, 28));
        assert_eq!(add_months(d(2026, 11, 15), 3), d(2027, 2, 15));
    }

    #[test]
    fn first_last_day_and_diff() {
        assert_eq!(get_last_day(d(2026, 2, 3)), d(2026, 2, 28));
        assert_eq!(get_last_day(d(2026, 12, 31)), d(2026, 12, 31));
        assert_eq!(get_first_day(d(2026, 12, 31)), d(2026, 12, 1));
        assert_eq!(add_days(d(2026, 12, 31), 1), d(2027, 1, 1));
        assert_eq!(add_days(d(2026, 1, 1), -1), d(2025, 12, 31));
        assert_eq!(date_diff(d(2026, 3, 1), d(2026, 2, 1)), 28);
    }

    #[test]
    fn getdate_reads_text() {
        assert_eq!(getdate(&json!("2026-12-23")), Some(d(2026, 12, 23)));
        assert_eq!(getdate(&json!("2026-12-23 10:00:00")), Some(d(2026, 12, 23)));
        assert_eq!(getdate(&json!("")), None);
        assert_eq!(getdate(&Value::Null), None);
    }
}
