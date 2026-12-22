//! Fungsi whitelist modul Quality untuk `/api/method` (`@frappe.whitelist` di `quality_procedure.py`).

use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::Value;
use frappe_core::method::Method;
use frappe_core::nestedset::{self, TreeNode};
use frappe_core::{Ctx, Registry, Result, Row, resource};

use crate::QualityProcedure;

/// Path Python `get_children` Quality Procedure.
pub const GET_CHILDREN: &str =
    "erpnext.quality_management.doctype.quality_procedure.quality_procedure.get_children";
/// Path Python `add_node` Quality Procedure.
pub const ADD_NODE: &str = "erpnext.quality_management.doctype.quality_procedure.quality_procedure.add_node";

/// Argumen `get_children`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct GetChildren {
    /// DocType pohon (selalu `Quality Procedure`).
    pub doctype: String,
    /// Induk yang dibuka; kosong atau `All Quality Procedures` untuk root.
    #[serde(default)]
    pub parent: Option<String>,
    /// Dikirim tampilan pohon, tidak dipakai (sama dengan Python).
    #[serde(default)]
    pub parent_quality_procedure: Option<String>,
    /// Dikirim tampilan pohon, tidak dipakai (sama dengan Python).
    #[serde(default)]
    pub is_root: bool,
}

/// `get_children`: anak `parent` di tampilan pohon ([`QualityProcedure::get_children`]).
pub fn get_children(ctx: &mut Ctx<'_>, args: GetChildren) -> Result<Vec<TreeNode>> {
    QualityProcedure::get_children(ctx, args.parent.as_deref())
}

/// `add_node` (POST): Quality Procedure baru dari form tampilan pohon (`make_tree_args`). Induk
/// `All Quality Procedures` berarti root. Beda dengan Python: DocType selalu Quality Procedure, bukan nilai `doctype`
/// dari form.
pub fn add_node(ctx: &mut Ctx<'_>, args: Row) -> Result<Row> {
    let mut args = nestedset::make_tree_args(args)?;
    let parent = "parent_quality_procedure";
    if args.get(parent).and_then(Value::as_str) == Some("All Quality Procedures") {
        args.insert(parent.into(), Value::Null);
    }
    resource::create_doc(ctx, QualityProcedure::DOCTYPE, args)
}

/// Mendaftarkan fungsi whitelist dan hook `enforce_website_user_check` ERPNext.
pub fn register(reg: &mut Registry) -> &mut Registry {
    reg.enforce_website_user_check("erpnext")
        .whitelist(GET_CHILDREN, Method::new(get_children))
        .whitelist(ADD_NODE, Method::new(add_node).methods(&["POST"]))
}
