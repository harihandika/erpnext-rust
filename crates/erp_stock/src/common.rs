//! Bantuan bersama dokumen stok: akses field, angka, dan presisi.

use frappe_core::float::rounded;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::rust_decimal::prelude::{FromPrimitive, ToPrimitive};
use frappe_core::meta::serde_json::{Number, Value};
use frappe_core::num::{Rounding, cint};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result};

pub(crate) fn set(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

pub(crate) fn s(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("")
}

pub(crate) fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

pub(crate) fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

pub(crate) fn flag(row: &Row, key: &str) -> bool {
    row.get(key).is_some_and(|v| cint(v, 0) != 0)
}

pub(crate) fn float(value: Decimal) -> f64 {
    value.to_f64().unwrap_or(0.0)
}

pub(crate) fn decimal(value: f64) -> Decimal {
    Decimal::from_f64(value).map_or(Decimal::ZERO, |d| d.round_dp(9).normalize())
}

/// Nilai angka untuk `set_value`.
pub(crate) fn number(value: Decimal) -> Value {
    Number::from_f64(float(value)).map_or(Value::from(0), Value::Number)
}

pub(crate) fn row_of(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Row> {
    Ok(store::get(ctx.store, doctype, name)?.unwrap_or_default())
}

/// Presisi mata uang dan kuantitas dengan metode pembulatan sistem.
#[derive(Clone, Copy)]
pub(crate) struct Precision {
    currency: u32,
    float: u32,
    rounding: Rounding,
}

impl Precision {
    pub(crate) fn of(ctx: &Ctx<'_>) -> Precision {
        let float = ctx.numbers.float_precision.unwrap_or(0);
        Precision {
            currency: ctx
                .numbers
                .currency_precision
                .unwrap_or(ctx.numbers.number_format_precision),
            float: if float == 0 { 3 } else { float },
            rounding: ctx.numbers.rounding,
        }
    }

    pub(crate) fn currency_precision(self) -> u32 {
        self.currency
    }

    pub(crate) fn float_precision(self) -> u32 {
        self.float
    }

    pub(crate) fn money(self, value: f64) -> f64 {
        rounded(value, self.currency, self.rounding)
    }

    pub(crate) fn qty(self, value: f64) -> f64 {
        rounded(value, self.float, self.rounding)
    }
}

/// Field Item Default untuk company: milik Item, lalu Item Group, lalu Brand.
pub(crate) fn item_default(
    ctx: &mut Ctx<'_>,
    item_code: &str,
    company: &str,
    field: &str,
) -> Result<Option<String>> {
    if !ctx.registry.has("Item Default") {
        return Ok(None);
    }
    let item = row_of(ctx, "Item", item_code)?;
    let sources = [
        ("Item", item_code.to_string()),
        ("Item Group", text(&item, "item_group").to_string()),
        ("Brand", text(&item, "brand").to_string()),
    ];
    for (parenttype, parent) in sources {
        if parent.is_empty() {
            continue;
        }
        let filters = [
            ("parent", Value::from(parent.as_str())),
            ("parenttype", Value::from(parenttype)),
            ("company", Value::from(company)),
        ];
        let value = ctx
            .store
            .find("Item Default", &filters)?
            .iter()
            .map(|d| text(d, field).to_string())
            .find(|v| !v.is_empty());
        if value.is_some() {
            return Ok(value);
        }
    }
    Ok(None)
}
