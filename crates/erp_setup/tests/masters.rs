//! SET-02: master data Setup.

use erp_setup::controllers::{is_holiday, validate_terms, validate_uoms_are_enabled};
use erp_setup::{
    AuthorizationRule, Brand, CurrencyExchange, CustomerGroup, Department, EmployeeGroup, HolidayList,
    ItemGroup, SalesPartner, SalesPerson, SupplierGroup, TermsAndConditions, Territory, Uom,
    UomConversionFactor, Vehicle,
};
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::rename::{RenameOptions, rename};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, document, store, test_store};

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    Ok(reg)
}

fn doc<T: frappe_core::meta::serde::de::DeserializeOwned>(v: Value) -> Result<T> {
    Ok(serde_json::from_value(v)?)
}

fn insert<T: frappe_core::Controller>(ctx: &mut Ctx<'_>, v: Value) -> Result<T> {
    let mut d: T = doc(v)?;
    document::insert(ctx, &mut d)?;
    Ok(d)
}

fn message<T: std::fmt::Debug>(r: Result<T>) -> String {
    match r {
        Err(e) => e.to_string(),
        Ok(v) => panic!("expected error, got {v:?}"),
    }
}

macro_rules! setup {
    ($ctx:ident) => {
        let reg = registry()?;
        let mut store = test_store(&reg)?;
        let mut $ctx = Ctx::new(&mut *store, &reg, "Administrator");
        $ctx.clock = || {
            NaiveDate::from_ymd_opt(2026, 12, 22)
                .and_then(|d| d.and_hms_opt(8, 0, 0))
                .unwrap_or_default()
        };
    };
}

#[test]
fn uom_and_currency_exchange() -> Result<()> {
    setup!(ctx);
    for name in ["Kg", "Gram", "Nos"] {
        insert::<Uom>(
            &mut ctx,
            json!({"uom_name": name, "enabled": i32::from(name != "Nos")}),
        )?;
    }
    assert_eq!(
        message(validate_uoms_are_enabled(&mut ctx, &["Kg", "Nos", ""])),
        "Unit of Measure Nos is disabled."
    );
    // UOM Category milik modul Stock (belum diport): Link-nya tidak dicek.
    ctx.flags.ignore_links = true;
    let factor = |from: &str, to: &str, value: f64| json!({"from_uom": from, "to_uom": to, "value": value, "category": "Mass"});
    insert::<UomConversionFactor>(&mut ctx, factor("Kg", "Gram", 1000.0))?;
    for (input, expected) in [
        (
            factor("Gram", "Kg", 0.001),
            "A conversion factor already exists between these UOMs.",
        ),
        (factor("Kg", "Kg", 1.0), "From UOM and To UOM must be different."),
        (factor("Kg", "Nos", 0.0), "Value must be greater than zero."),
    ] {
        assert_eq!(message(insert::<UomConversionFactor>(&mut ctx, input)), expected);
    }

    ctx.flags.ignore_links = false;
    for code in ["IDR", "USD"] {
        insert::<frappe_core::doctypes::Currency>(&mut ctx, json!({"currency_name": code}))?;
    }
    let exchange = |from: &str, to: &str, rate: f64, buying: i32| {
        json!({"from_currency": from, "to_currency": to, "exchange_rate": rate, "for_buying": buying,
            "for_selling": 1 - buying})
    };
    let e: CurrencyExchange = insert(&mut ctx, exchange("USD", "IDR", 15750.0, 1))?;
    assert_eq!(e.base.name, "2026-12-22-USD-IDR-Buying");
    assert_eq!(
        message(insert::<CurrencyExchange>(
            &mut ctx,
            exchange("USD", "USD", 1.0, 0)
        )),
        "From Currency and To Currency cannot be same"
    );
    assert!(
        message(insert::<CurrencyExchange>(
            &mut ctx,
            exchange("IDR", "USD", -1.0, 0)
        ))
        .contains("greater")
    );
    Ok(())
}

#[test]
fn trees_get_a_single_root() -> Result<()> {
    setup!(ctx);
    let root: ItemGroup = insert(
        &mut ctx,
        json!({"item_group_name": "All Item Groups", "is_group": 1}),
    )?;
    let child: ItemGroup = insert(&mut ctx, json!({"item_group_name": "Raw Material"}))?;
    assert_eq!(child.parent_item_group.as_deref(), Some("All Item Groups"));
    let root: ItemGroup = document::get(&mut ctx, &root.base.name)?;
    assert_eq!((root.lft, root.rgt), (1, 4));
    assert!(document::delete::<ItemGroup>(&mut ctx, "All Item Groups").is_err());
    document::delete::<ItemGroup>(&mut ctx, "Raw Material")?;

    insert::<Territory>(
        &mut ctx,
        json!({"territory_name": "All Territories", "is_group": 1}),
    )?;
    let t: Territory = insert(&mut ctx, json!({"territory_name": "Jawa"}))?;
    assert_eq!(t.parent_territory.as_deref(), Some("All Territories"));
    assert_eq!(
        message(insert::<Territory>(
            &mut ctx,
            json!({"territory_name": "Bali",
            "targets": [{"target_qty": 0, "target_amount": 0}]})
        )),
        "Either target qty or target amount is mandatory"
    );

    insert::<CustomerGroup>(&mut ctx, json!({"customer_group_name": "All", "is_group": 1}))?;
    let c: CustomerGroup = insert(&mut ctx, json!({"customer_group_name": "Retail"}))?;
    assert_eq!(c.parent_customer_group.as_deref(), Some("All"));
    // Company tidak diisi di tes ini.
    ctx.flags.ignore_links = true;
    insert::<SupplierGroup>(
        &mut ctx,
        json!({"supplier_group_name": "All Suppliers", "is_group": 1}),
    )?;
    assert_eq!(
        message(insert::<SupplierGroup>(
            &mut ctx,
            json!({"supplier_group_name": "Lokal",
            "accounts": [{"company": "A"}, {"company": "A"}]})
        )),
        "There can only be 1 Account per Company in Supplier Group Lokal"
    );

    insert::<SalesPerson>(
        &mut ctx,
        json!({"sales_person_name": "Sales Team", "is_group": 1, "enabled": 1}),
    )?;
    let p: SalesPerson = insert(&mut ctx, json!({"sales_person_name": "Budi", "enabled": 1}))?;
    assert_eq!(p.parent_sales_person.as_deref(), Some("Sales Team"));
    Ok(())
}

#[test]
fn department_uses_company_abbreviation() -> Result<()> {
    setup!(ctx);
    let company =
        json!({"name": "PT Contoh", "company_name": "PT Contoh", "abbr": "PC", "docstatus": 0, "idx": 0});
    ctx.store
        .insert("Company", company.as_object().cloned().unwrap_or_default())?;
    let root: Department = insert(
        &mut ctx,
        json!({"department_name": "All Departments", "is_group": 1, "company": "PT Contoh"}),
    )?;
    assert_eq!(root.base.name, "All Departments - PC");
    let mut d: Department = insert(
        &mut ctx,
        json!({"department_name": "Gudang", "company": "PT Contoh"}),
    )?;
    assert_eq!(d.base.name, "Gudang - PC");
    assert_eq!(d.parent_department.as_deref(), Some("All Departments - PC"));
    d.company = None;
    assert_eq!(
        message(document::save(&mut ctx, &mut d)),
        "Department company cannot be changed"
    );
    let renamed = rename::<Department>(
        &mut ctx,
        "Gudang - PC",
        "Logistik",
        RenameOptions {
            force: true,
            merge: false,
        },
    )?;
    assert_eq!(renamed, "Logistik - PC");
    Ok(())
}

#[test]
fn holiday_list_weekly_off_sorting_and_duplicates() -> Result<()> {
    setup!(ctx);
    let mut list: HolidayList = doc(json!({"holiday_list_name": "2026", "from_date": "2026-12-01",
        "to_date": "2026-12-31", "weekly_off": "Sunday",
        "holidays": [{"holiday_date": "2026-12-25", "description": "Natal"}]}))?;
    list.add_weekly_off_dates()?;
    document::insert(&mut ctx, &mut list)?;
    assert_eq!(list.total_holidays.to_string(), "5");
    assert_eq!(
        list.holidays[0].description.as_deref(),
        Some("Natal"),
        "libur bukan mingguan dulu"
    );
    assert_eq!(
        list.holidays[1].holiday_date,
        NaiveDate::from_ymd_opt(2026, 12, 6)
    );
    let christmas = NaiveDate::from_ymd_opt(2026, 12, 25).unwrap_or_default();
    assert!(is_holiday(&mut ctx, "2026", christmas, false)?);
    assert!(!is_holiday(&mut ctx, "2026", christmas, true)?);

    let outside = json!({"holiday_list_name": "x", "from_date": "2026-01-01", "to_date": "2026-01-31",
        "holidays": [{"holiday_date": "2026-02-01", "description": "a"}]});
    assert_eq!(
        message(insert::<HolidayList>(&mut ctx, outside)),
        "The holiday on 01-02-2026 is not between From Date and To Date"
    );
    let twice = json!({"holiday_list_name": "y", "from_date": "2026-01-01", "to_date": "2026-01-31",
        "holidays": [{"holiday_date": "2026-01-02", "description": "a"},
            {"holiday_date": "2026-01-02", "description": "b"}]});
    assert_eq!(
        message(insert::<HolidayList>(&mut ctx, twice)),
        "Holiday Date 02-01-2026 added multiple times"
    );
    Ok(())
}

#[test]
fn authorization_partner_vehicle_group_terms_brand() -> Result<()> {
    setup!(ctx);
    let rule = json!({"transaction": "Sales Order", "based_on": "Average Discount", "value": 10,
        "approving_role": "Sales Manager", "master_name": "diabaikan"});
    store::get(ctx.store, "Role", "Sales Manager")?;
    frappe_core::users::add_role(&mut ctx, "Sales Manager", true)?;
    let saved: AuthorizationRule = insert(&mut ctx, rule.clone())?;
    assert!(saved.master_name.as_deref().is_none_or(str::is_empty));
    assert!(message(insert::<AuthorizationRule>(&mut ctx, rule)).starts_with("Duplicate Entry"));
    assert_eq!(
        message(insert::<AuthorizationRule>(
            &mut ctx,
            json!({"transaction": "Purchase Order",
            "based_on": "Average Discount", "approving_role": "Sales Manager"})
        )),
        "Cannot set authorization on basis of Discount for Purchase Order"
    );

    // Territory tidak dibuat di tes ini.
    let partner: SalesPartner = ctx.with_flags(
        |f| f.ignore_links = true,
        |ctx| {
            insert(
                ctx,
                json!({"partner_name": "Mitra Jaya", "commission_rate": 5, "territory": "Jawa",
                    "partner_website": "http://mitra.id"}),
            )
        },
    )?;
    assert_eq!(partner.route.as_deref(), Some("partners/mitra_jaya"));
    assert_eq!(partner.partner_website.as_deref(), Some("https://mitra.id"));

    let vehicle = json!({"license_plate": "B 1", "make": "a", "model": "b", "last_odometer": 1,
        "fuel_type": "Petrol", "uom": "Kg", "carbon_check_date": "2027-01-01"});
    ctx.with_flags(
        |f| f.ignore_links = true,
        |ctx| {
            assert_eq!(
                message(insert::<Vehicle>(ctx, vehicle)),
                "Last carbon check date cannot be a future date"
            );
            assert_eq!(
                message(insert::<EmployeeGroup>(
                    ctx,
                    json!({"employee_group_name": "G",
                    "employee_list": [{"employee": "E1"}, {"employee": "E1"}]})
                )),
                "An employee can only appear once in an Employee Group"
            );
            assert_eq!(
                message(insert::<Brand>(
                    ctx,
                    json!({"brand": "B",
                    "brand_defaults": [{"company": "A"}, {"company": "A"}]})
                )),
                "Cannot set multiple Item Defaults for a company."
            );
            Ok(())
        },
    )?;

    let terms: TermsAndConditions = insert(&mut ctx, json!({"title": "Jual", "selling": 1, "buying": 0}))?;
    validate_terms(&mut ctx, &terms.base.name, Some("selling"))?;
    assert_eq!(
        message(validate_terms(&mut ctx, "Jual", Some("buying"))),
        "Terms and Conditions Jual is not applicable to Buying"
    );
    Ok(())
}
