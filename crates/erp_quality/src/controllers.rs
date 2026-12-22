//! Controller Quality Management. Port `erpnext/quality_management/doctype/*/*.py`.

use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde_json::Value;
use frappe_core::nestedset::{self, TreeNode};
use frappe_core::num::cint;
use frappe_core::query::{self, Filter, ListQuery};
use frappe_core::{Ctx, Error, Perm, Result, Row, permissions};

use crate::*;

impl Controller for NonConformance {}
impl Controller for QualityGoal {}
impl Controller for QualityMeeting {}

/// Baris yang perlu dicek ulang (`get_parameters_to_validate` / `get_reviews_to_validate`): semua baris bila
/// tidak ada versi lama yang sebanding, selain itu hanya baris baru atau yang nilai `key`-nya berubah.
fn rows_to_validate<'r, R: DocTypeInfo>(
    rows: &'r [R],
    before: Option<&[R]>,
    key: fn(&R) -> &Option<String>,
) -> Vec<&'r R> {
    let Some(before) = before else {
        return rows.iter().collect();
    };
    rows.iter()
        .filter(|r| {
            !before
                .iter()
                .any(|b| b.base().name == r.base().name && key(b) == key(r))
        })
        .collect()
}

fn show(v: &Option<String>) -> &str {
    v.as_deref().unwrap_or("")
}

impl Controller for QualityAction {
    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        let done = !self.resolutions.is_empty()
            && self
                .resolutions
                .iter()
                .all(|d| d.status.as_deref() == Some("Completed"));
        self.status = Some(if done { "Completed" } else { "Open" }.into());
        Ok(())
    }
}

impl Controller for QualityFeedbackTemplate {
    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        let mut seen = Vec::new();
        for d in &self.parameters {
            if seen.contains(&&d.parameter) {
                return Err(Error::validation(format!(
                    "Row #{}: Parameter {} is already added",
                    d.base.idx,
                    show(&d.parameter)
                )));
            }
            seen.push(&d.parameter);
        }
        Ok(())
    }
}

impl QualityFeedback {
    /// Mengisi parameter dari template (`set_parameters`, juga dipanggil dari UI).
    pub fn set_parameters(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(template) = self.template.clone() else {
            return Ok(());
        };
        let template: QualityFeedbackTemplate = document::get(ctx, &template)?;
        self.parameters = template
            .parameters
            .into_iter()
            .map(|d| QualityFeedbackParameter {
                parameter: d.parameter,
                ..Default::default()
            })
            .collect();
        Ok(())
    }
}

impl Controller for QualityFeedback {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.document_name.is_none() {
            self.document_type = Some("User".into());
            self.document_name = Some(ctx.user.clone());
        }
        if self.parameters.is_empty() {
            return self.set_parameters(ctx);
        }
        let allowed: Vec<Option<String>> = match &self.template {
            Some(t) => document::get::<QualityFeedbackTemplate>(ctx, t)?
                .parameters
                .into_iter()
                .map(|d| d.parameter)
                .collect(),
            None => Vec::new(),
        };
        let before = document::previous(ctx, self)?.filter(|p| p.template == self.template);
        for d in rows_to_validate(
            &self.parameters,
            before.as_ref().map(|p| p.parameters.as_slice()),
            |d| &d.parameter,
        ) {
            if !allowed.contains(&d.parameter) {
                return Err(Error::validation(format!(
                    "Row #{}: Parameter {} is not part of Quality Feedback Template {}",
                    d.base.idx,
                    show(&d.parameter),
                    show(&self.template)
                )));
            }
        }
        Ok(())
    }
}

impl Controller for QualityReview {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let goal: Option<QualityGoal> = match &self.goal {
            Some(g) => Some(document::get(ctx, g)?),
            None => None,
        };
        let objectives = goal.map(|g| g.objectives).unwrap_or_default();
        if self.reviews.is_empty() {
            self.reviews = objectives
                .into_iter()
                .map(|d| QualityReviewObjective {
                    objective: d.objective,
                    target: d.target,
                    uom: d.uom,
                    status: Some("Open".into()),
                    ..Default::default()
                })
                .collect();
        } else {
            let before = document::previous(ctx, self)?.filter(|p| p.goal == self.goal);
            for d in rows_to_validate(
                &self.reviews,
                before.as_ref().map(|p| p.reviews.as_slice()),
                |d| &d.objective,
            ) {
                if !objectives.iter().any(|o| o.objective == d.objective) {
                    return Err(Error::validation(format!(
                        "Row #{}: Objective {} is not part of Quality Goal {}",
                        d.base.idx,
                        show(&d.objective),
                        show(&self.goal)
                    )));
                }
            }
        }
        let status = |s: &str| self.reviews.iter().any(|d| d.status.as_deref() == Some(s));
        let all_done = self
            .reviews
            .iter()
            .all(|d| matches!(d.status.as_deref(), Some("Passed" | "Failed")));
        self.status = Some(
            match (self.reviews.is_empty() || !all_done, status("Failed")) {
                (true, _) => "Open",
                (false, true) => "Failed",
                (false, false) => "Passed",
            }
            .into(),
        );
        Ok(())
    }
}

/// `quality_procedure.py`: pohon (`NestedSet`) yang anaknya juga dicatat di tabel `processes`. Field induk
/// dan tabel itu dijaga tetap sinkron dua arah.
impl Controller for QualityProcedure {
    // `validate_nsm_parent` sengaja tidak dipanggil (di Python di-override menjadi `pass`).

    fn before_save(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.check_for_incorrect_child(ctx)
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        nestedset::on_update(ctx, self)?;
        self.set_parent(ctx)?;
        self.remove_parent_from_old_child(ctx)?;
        self.add_child_to_parent(ctx)?;
        self.remove_child_from_old_parent(ctx)
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let name = self.base.name.clone();
        for row in ctx.store.find(
            "Quality Procedure Process",
            &[("procedure", Value::from(name.as_str()))],
        )? {
            let mut cleared = Row::new();
            cleared.insert("name".into(), row["name"].clone());
            cleared.insert("procedure".into(), Value::from(""));
            ctx.store.update("Quality Procedure Process", cleared)?;
        }
        nestedset::on_trash(ctx, self)
    }
}

impl QualityProcedure {
    /// `get_children` (whitelisted, untuk tampilan pohon): anak `parent` menurut tabel `processes`, atau root bila
    /// `parent` kosong / `All Quality Procedures`. Butuh permission read.
    pub fn get_children(ctx: &mut Ctx<'_>, parent: Option<&str>) -> Result<Vec<TreeNode>> {
        let is_group = |r: &Row| cint(r.get("is_group").unwrap_or(&Value::Null), 0) != 0;
        let Some(parent) = parent.filter(|p| !p.is_empty() && *p != "All Quality Procedures") else {
            let roots = ListQuery::filtered(vec![Filter::eq("parent_quality_procedure", "")])
                .fields(&["name", "is_group"])
                .order_by("name");
            return Ok(query::get_list(ctx, Self::DOCTYPE, &roots)?
                .iter()
                .map(|r| TreeNode {
                    value: Self::text(r, "name"),
                    expandable: is_group(r),
                })
                .collect());
        };
        let doc: QualityProcedure = document::get(ctx, parent)?;
        permissions::check_doc(ctx, &doc, Perm::Read)?;
        let mut out = Vec::new();
        for procedure in doc.child_procedures() {
            let row = frappe_core::store::get(ctx.store, Self::DOCTYPE, procedure)?;
            out.push(TreeNode {
                value: procedure.into(),
                expandable: row.as_ref().is_some_and(is_group),
            });
        }
        Ok(out)
    }

    fn text(row: &Row, key: &str) -> String {
        row.get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    fn child_procedures(&self) -> impl Iterator<Item = &str> {
        self.processes
            .iter()
            .filter_map(|d| d.procedure.as_deref())
            .filter(|p| !p.is_empty())
    }

    fn parent_of(ctx: &mut Ctx<'_>, procedure: &str) -> Result<Option<String>> {
        let row = frappe_core::store::get(ctx.store, Self::DOCTYPE, procedure)?;
        Ok(row
            .and_then(|r| {
                r.get("parent_quality_procedure")
                    .and_then(Value::as_str)
                    .map(String::from)
            })
            .filter(|p| !p.is_empty()))
    }

    fn check_for_incorrect_child(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let children: Vec<String> = self.child_procedures().map(String::from).collect();
        for child in children {
            self.is_group = true;
            if let Some(parent) = Self::parent_of(ctx, &child)?.filter(|p| *p != self.base.name) {
                return Err(Error::validation(format!(
                    "<strong>{child}</strong> already has a Parent Procedure <strong>{parent}</strong>."
                )));
            }
        }
        Ok(())
    }

    /// Isi `Parent Procedure` di prosedur anak yang belum punya induk.
    fn set_parent(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let children: Vec<String> = self.child_procedures().map(String::from).collect();
        for child in children {
            if Self::parent_of(ctx, &child)?.is_none() {
                let parent = Some(self.base.name.clone());
                self.set_parent_of_child(ctx, &child, parent)?;
            }
        }
        Ok(())
    }

    /// Kosongkan `Parent Procedure` di prosedur anak yang dihapus dari tabel `processes`.
    fn remove_parent_from_old_child(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(old) = document::previous(ctx, self)? else {
            return Ok(());
        };
        let current: Vec<&str> = self.child_procedures().collect();
        let removed: Vec<String> = old
            .child_procedures()
            .filter(|p| !current.contains(p))
            .map(String::from)
            .collect();
        for child in removed {
            if Self::parent_of(ctx, &child)?.as_deref() == Some(self.base.name.as_str()) {
                self.set_parent_of_child(ctx, &child, None)?;
            }
        }
        Ok(())
    }

    fn set_parent_of_child(
        &mut self,
        ctx: &mut Ctx<'_>,
        procedure: &str,
        parent: Option<String>,
    ) -> Result<()> {
        let mut child: QualityProcedure = document::get(ctx, procedure)?;
        child.parent_quality_procedure = parent;
        document::save(ctx, &mut child)?;
        let me: QualityProcedure = document::get(ctx, &self.base.name)?;
        (self.lft, self.rgt) = (me.lft, me.rgt);
        Ok(())
    }

    /// Tambahkan prosedur ini ke tabel `processes` milik induknya.
    fn add_child_to_parent(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(parent) = self.parent_quality_procedure.clone().filter(|p| !p.is_empty()) else {
            return Ok(());
        };
        let mut parent: QualityProcedure = document::get(ctx, &parent)?;
        if !parent.child_procedures().any(|p| p == self.base.name) {
            parent.processes.push(QualityProcedureProcess {
                procedure: Some(self.base.name.clone()),
                process_description: Some(self.base.name.clone()),
                ..Default::default()
            });
            document::save(ctx, &mut parent)?;
        }
        Ok(())
    }

    /// Hapus prosedur ini dari tabel `processes` induk lama setelah induknya diganti.
    fn remove_child_from_old_parent(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(old_parent) = document::previous(ctx, self)?
            .and_then(|old| old.parent_quality_procedure)
            .filter(|p| !p.is_empty())
        else {
            return Ok(());
        };
        if self.parent_quality_procedure.as_deref() == Some(old_parent.as_str()) {
            return Ok(());
        }
        let mut parent: QualityProcedure = document::get(ctx, &old_parent)?;
        let before = parent.processes.len();
        parent
            .processes
            .retain(|d| d.procedure.as_deref() != Some(self.base.name.as_str()));
        if parent.processes.len() != before {
            document::save(ctx, &mut parent)?;
        }
        Ok(())
    }
}
