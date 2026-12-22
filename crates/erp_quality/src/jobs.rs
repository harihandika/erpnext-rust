//! Job terjadwal Quality Management (QMS-08-001). Port `quality_review.review` (hook `daily_maintenance`).

use frappe_core::document;
use frappe_core::meta::chrono::{Datelike, NaiveDate};
use frappe_core::meta::serde_json::Value;
use frappe_core::{Ctx, Result};

use crate::QualityReview;

/// Membuat Quality Review hari ini untuk setiap Quality Goal yang jadwalnya jatuh hari ini.
pub fn review(ctx: &mut Ctx<'_>) -> Result<()> {
    let today = ctx.now().date();
    for goal in ctx.store.find("Quality Goal", &[])? {
        let field = |k: &str| goal.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let due = match field("frequency").as_str() {
            "Daily" => true,
            "Weekly" => field("weekday") == today.format("%A").to_string(),
            "Monthly" => is_review_date(&field("date"), today),
            "Quarterly" => is_review_date(&field("date"), today) && matches!(today.month(), 1 | 4 | 7 | 10),
            _ => false,
        };
        if due {
            create_review(ctx, &field("name"), today)?;
        }
    }
    Ok(())
}

/// Tanggal review bulanan: `min(tanggal goal, hari terakhir bulan) == hari ini`.
fn is_review_date(goal_date: &str, today: NaiveDate) -> bool {
    let last = (28..=31)
        .rev()
        .find(|d| today.with_day(*d).is_some())
        .unwrap_or(28);
    goal_date.trim().parse::<u32>().unwrap_or(0).min(last) == today.day()
}

/// Membuat satu Quality Review untuk `goal` pada `date`, kecuali sudah ada (`create_review`).
pub fn create_review(ctx: &mut Ctx<'_>, goal: &str, date: NaiveDate) -> Result<()> {
    let filters = [
        ("goal", Value::from(goal)),
        ("date", Value::from(date.format("%Y-%m-%d").to_string())),
    ];
    if !ctx.store.find("Quality Review", &filters)?.is_empty() {
        return Ok(());
    }
    let mut review: QualityReview = document::new_doc(ctx)?;
    review.goal = Some(goal.into());
    review.date = Some(date);
    ctx.with_flags(
        |f| f.ignore_permissions = true,
        |ctx| document::insert(ctx, &mut review),
    )
}
