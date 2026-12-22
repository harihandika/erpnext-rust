//! Faktor konversi satuan baris transaksi (`get_uom_details` / `get_conversion_factor`).

use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::Value;
use frappe_core::num::flt;
use frappe_core::{Ctx, Error, Result};

/// Faktor `uom` terhadap `stock_uom` dari tabel UOM milik Item. Nilai kiriman klien tidak dipakai; satuan yang tidak
/// ada di tabel ditolak (konversi umum dari `UOM Conversion Factor` belum diport).
pub fn conversion_factor(ctx: &mut Ctx<'_>, item: &str, uom: &str, stock_uom: &str) -> Result<Decimal> {
    if uom.is_empty() || uom == stock_uom {
        return Ok(Decimal::ONE);
    }
    let factor = if ctx.registry.has("UOM Conversion Detail") {
        let filters = [
            ("parenttype", Value::from("Item")),
            ("parent", Value::from(item)),
            ("uom", Value::from(uom)),
        ];
        ctx.store
            .find("UOM Conversion Detail", &filters)?
            .first()
            .and_then(|r| r.get("conversion_factor"))
            .map(flt)
    } else {
        None
    };
    factor.filter(|f| *f > Decimal::ZERO).ok_or_else(|| {
        Error::validation(format!(
            "UOM Conversion factor for {uom} is not set in Item {item}"
        ))
    })
}
