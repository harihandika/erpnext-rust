//! Setting site dari System Settings yang dipakai setiap permintaan dan tick scheduler: zona waktu
//! (`get_system_timezone`), format dan presisi angka, cara pembulatan, serta setting permission. Di Python nilai ini
//! dibaca saat dibutuhkan (`frappe.get_system_settings`, `frappe.db.get_default`); di Rust dibaca sekali ke [`Ctx`].

use frappe_meta::chrono::{NaiveDateTime, Offset, TimeZone};
use frappe_meta::serde_json::Value;

use crate::num::{NumberSettings, Rounding, cint};
use crate::store::Row;
use crate::{Ctx, Error, Result, single};

/// Zona waktu bila System Settings kosong. Frappe memakai `Asia/Kolkata`.
pub const DEFAULT_TIME_ZONE: &str = "Asia/Kolkata";

/// Selisih `time_zone` dari UTC (detik) pada waktu UTC `utc`; memperhitungkan DST.
pub fn utc_offset(time_zone: &str, utc: NaiveDateTime) -> Result<i64> {
    let tz: chrono_tz::Tz = time_zone
        .parse()
        .map_err(|_| Error::validation(format!("Zona waktu tidak dikenal: {time_zone}")))?;
    Ok(i64::from(
        tz.offset_from_utc_datetime(&utc).fix().local_minus_utc(),
    ))
}

/// `get_number_format_info(format)`: jumlah desimal format angka; format tak dikenal memakai `#,###.##`.
pub fn number_format_precision(format: &str) -> u32 {
    match format {
        "#,###.###" => 3,
        "#.###" | "#,###" => 0,
        "#.########" => 8,
        _ => 2,
    }
}

fn text(row: &Row, key: &str) -> String {
    row.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Presisi dari Select (`"3"`); kosong atau 0 berarti tidak di-set.
fn precision(row: &Row, key: &str) -> Option<u32> {
    u32::try_from(cint(row.get(key).unwrap_or(&Value::Null), 0))
        .ok()
        .filter(|p| *p > 0)
}

/// Membaca System Settings ke `ctx`: `utc_offset_secs` dari `time_zone` pada jam `ctx.clock`, `numbers`, dan
/// `permission`.
pub fn apply_system_settings(ctx: &mut Ctx<'_>) -> Result<()> {
    let meta = ctx.doctype("System Settings")?;
    let row = single::load_row(ctx, meta)?;
    let time_zone = text(&row, "time_zone");
    let time_zone = if time_zone.is_empty() {
        DEFAULT_TIME_ZONE
    } else {
        time_zone.as_str()
    };
    ctx.utc_offset_secs = utc_offset(time_zone, (ctx.clock)())?;
    let rounding_method = text(&row, "rounding_method");
    ctx.numbers = NumberSettings {
        rounding: Rounding::from_setting(&rounding_method).ok_or_else(|| {
            Error::validation_kind(
                "InvalidRoundingMethod",
                format!("Unknown rounding method {rounding_method}"),
            )
        })?,
        currency_precision: precision(&row, "currency_precision"),
        float_precision: precision(&row, "float_precision"),
        number_format_precision: number_format_precision(&text(&row, "number_format")),
    };
    ctx.number_format = text(&row, "number_format");
    let check = |key: &str| cint(row.get(key).unwrap_or(&Value::Null), 0) != 0;
    ctx.permission.strict_user_permissions = check("apply_strict_user_permissions");
    ctx.permission.disable_document_sharing = check("disable_document_sharing");
    Ok(())
}

#[cfg(test)]
mod tests {
    use frappe_meta::chrono::NaiveDate;

    use super::*;

    fn at(y: i32, m: u32, d: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d)
            .and_then(|d| d.and_hms_opt(12, 0, 0))
            .unwrap_or_default()
    }

    #[test]
    fn offsets_follow_tz_database() -> Result<()> {
        assert_eq!(utc_offset("Asia/Jakarta", at(2026, 12, 22))?, 7 * 3600);
        assert_eq!(utc_offset(DEFAULT_TIME_ZONE, at(2026, 12, 22))?, 19800);
        assert_eq!(utc_offset("Europe/Berlin", at(2026, 1, 15))?, 3600);
        assert_eq!(utc_offset("Europe/Berlin", at(2026, 7, 15))?, 7200, "DST");
        assert!(utc_offset("Mars/Olympus", at(2026, 1, 1)).is_err());
        Ok(())
    }

    #[test]
    fn number_formats_like_frappe() {
        assert_eq!(number_format_precision("#,###.##"), 2);
        assert_eq!(number_format_precision("#.###,##"), 2);
        assert_eq!(number_format_precision("#,###.###"), 3);
        assert_eq!(number_format_precision("#.###"), 0);
        assert_eq!(number_format_precision(""), 2);
    }
}
