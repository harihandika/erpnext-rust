//! Fungsi whitelist modul Quality untuk `/api/method` (`@frappe.whitelist` di `quality_procedure.py` dan
//! `quality_feedback.py`).

use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::method::Method;
use frappe_core::nestedset::{self, TreeNode};
use frappe_core::permissions::{self, Perm};
use frappe_core::{Ctx, Registry, Result, Row, resource};

use crate::{QualityFeedback, QualityProcedure};

/// Path Python `get_children` Quality Procedure.
pub const GET_CHILDREN: &str =
    "erpnext.quality_management.doctype.quality_procedure.quality_procedure.get_children";
/// Path Python `add_node` Quality Procedure.
pub const ADD_NODE: &str = "erpnext.quality_management.doctype.quality_procedure.quality_procedure.add_node";

/// Path `set_parameters` Quality Feedback. Di Python ini method dokumen yang dipanggil lewat `run_doc_method`
/// (belum ada di frappe_core), jadi di sini didaftarkan dengan path modulnya sendiri.
pub const SET_PARAMETERS: &str =
    "erpnext.quality_management.doctype.quality_feedback.quality_feedback.set_parameters";

/// Argumen `set_parameters`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct SetParameters {
    /// Dokumen Quality Feedback dari form, sebagai objek atau teks JSON (`docs` pada `run_doc_method`).
    pub docs: Value,
}

/// `set_parameters` (POST): dokumen yang sama dengan tabel `parameters` diisi ulang dari template. Tidak
/// menyimpan. Butuh permission read.
pub fn set_parameters(ctx: &mut Ctx<'_>, args: SetParameters) -> Result<QualityFeedback> {
    let docs = match args.docs {
        Value::String(text) => serde_json::from_str(&text)?,
        other => other,
    };
    let mut feedback: QualityFeedback = serde_json::from_value(docs)?;
    permissions::check_doc(ctx, &feedback, Perm::Read)?;
    feedback.set_parameters(ctx)?;
    Ok(feedback)
}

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
        .whitelist(SET_PARAMETERS, Method::new(set_parameters).methods(&["POST"]))
}
