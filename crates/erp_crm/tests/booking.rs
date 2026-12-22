//! Appointment Booking Settings.

use erp_crm::AppointmentBookingSettings;
use frappe_core::meta::serde_json::{self, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, document, single, test_store};

#[test]
fn slots_and_holiday_list() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_crm::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    ctx.store.insert(
        "Holiday List",
        serde_json::from_value(
            json!({"name": "Libur", "from_date": "2000-01-01", "to_date": "2999-12-31",
            "docstatus": 0}),
        )?,
    )?;

    let slot = |from: &str, to: &str| {
        serde_json::from_value(json!({"day_of_week": "Monday", "from_time": from, "to_time": to}))
    };
    // galat menyimpan membuat salinan di memori usang, jadi dimuat ulang tiap kali
    let fresh = |ctx: &mut Ctx<'_>| -> Result<AppointmentBookingSettings> {
        let mut settings: AppointmentBookingSettings = single::get_doc(ctx)?;
        settings.appointment_duration = 30;
        settings.enable_scheduling = true;
        settings.holiday_list = Some("Libur".into());
        settings.advance_booking_days = 7;
        Ok(settings)
    };
    for (slots, expected) in [
        (vec![], "Please fill up"),
        (vec![slot("09:00:00", "09:45:00")?], "multiple of Appointment"),
        (vec![slot("10:00:00", "09:00:00")?], "cannot be later"),
        (
            vec![slot("10:00:00", "12:00:00")?, slot("09:00:00", "10:30:00")?],
            "cannot overlap: rows 2 and 1",
        ),
    ] {
        let mut settings = fresh(&mut ctx)?;
        settings.availability_of_slots = slots;
        let error = document::save(&mut ctx, &mut settings).expect_err(expected);
        assert!(error.to_string().contains(expected), "{error}");
    }
    let mut settings = fresh(&mut ctx)?;
    settings.availability_of_slots = vec![slot("09:00:00", "12:00:00")?];
    document::save(&mut ctx, &mut settings)?;
    Ok(())
}
