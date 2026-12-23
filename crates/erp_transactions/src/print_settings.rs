//! Template cetak tabel item dan pajak (`erpnext/controllers/print_settings.py`). Rust belum merender Print
//! Format; fungsi ini menghasilkan peta template yang sama untuk perender.

use std::collections::BTreeMap;

use frappe_core::meta::serde_json::Value;
use frappe_core::{Ctx, Result};

use crate::value::{flag, rows, setting_flag};

const INCLUDES: &str = "templates/print_formats/includes";

/// `doc.print_templates`, `doc.child_print_templates`, dan flag cetaknya.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PrintTemplates {
    /// Template per tabel atau bagian dokumen.
    pub templates: BTreeMap<String, String>,
    /// Template per kolom tabel anak: tabel → kolom → template.
    pub child_templates: BTreeMap<String, BTreeMap<String, String>>,
    /// `flags.compact_item_fields`.
    pub compact_item_fields: Vec<&'static str>,
    /// Print Settings `compact_item_print`: kolom tambahan disaring [`format_columns`].
    pub compact_items: bool,
    /// `flags.show_inclusive_tax_in_print`.
    pub show_inclusive_tax: bool,
}

fn include(name: &str) -> String {
    format!("{INCLUDES}/{name}.html")
}

/// `set_print_templates_for_item_table`.
pub fn item_table(compact_item_print: bool) -> PrintTemplates {
    let bundle = || {
        (
            "serial_and_batch_bundle".to_string(),
            include("serial_and_batch_bundle"),
        )
    };
    let mut items = BTreeMap::from([("qty".to_string(), include("item_table_qty")), bundle()]);
    if compact_item_print {
        items.insert("description".into(), include("item_table_description"));
    }
    PrintTemplates {
        templates: BTreeMap::from([("items".to_string(), include("items"))]),
        child_templates: BTreeMap::from([
            ("items".to_string(), items),
            ("packed_items".to_string(), BTreeMap::from([bundle()])),
            ("supplied_items".to_string(), BTreeMap::from([bundle()])),
        ]),
        compact_item_fields: vec!["description", "qty", "rate", "amount"],
        compact_items: compact_item_print,
        show_inclusive_tax: false,
    }
}

/// `set_print_templates_for_taxes`: total selalu; rincian pajak kecuali Accounts Settings menampilkannya sebagai
/// tabel.
pub fn add_taxes(ctx: &mut Ctx<'_>, doc: &Value, out: &mut PrintTemplates) -> Result<()> {
    out.show_inclusive_tax = setting_flag(ctx, "Accounts Settings", "show_inclusive_tax_in_print")?
        && rows(doc, "taxes")
            .iter()
            .any(|t| flag(t, "included_in_print_rate"));
    out.templates.insert("total".into(), include("total"));
    if !setting_flag(ctx, "Accounts Settings", "show_taxes_as_table_in_print")? {
        out.templates.insert("taxes".into(), include("taxes"));
    }
    Ok(())
}

/// `format_columns`: kolom di luar kolom ringkas, `image`, `item_code`, dan `item_name`.
pub fn format_columns<'c>(display_columns: &[&'c str], compact_fields: &[&str]) -> Vec<&'c str> {
    display_columns
        .iter()
        .copied()
        .filter(|c| !compact_fields.contains(c) && !["image", "item_code", "item_name"].contains(c))
        .collect()
}
