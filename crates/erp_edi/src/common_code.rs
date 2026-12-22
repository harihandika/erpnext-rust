//! Common Code (EDI-02-002): satu dokumen hanya boleh ditautkan ke satu kode per Code List. Belum: impor genericode.

use frappe_core::document::Controller;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde_json::Value;
use frappe_core::{Ctx, Error, Result};

use crate::CommonCode;

impl Controller for CommonCode {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let code_list = self.code_list.clone().unwrap_or_default();
        for link in &self.applies_to {
            let get = |key: &str| link.get(key).and_then(Value::as_str).unwrap_or("").to_string();
            let (doctype, name) = (get("link_doctype"), get("link_name"));
            let rows = ctx.store.find(
                "Dynamic Link",
                &[
                    ("parenttype", Value::from(Self::DOCTYPE)),
                    ("link_doctype", Value::from(doctype.as_str())),
                    ("link_name", Value::from(name.as_str())),
                ],
            )?;
            for row in rows {
                let parent = row.get("parent").and_then(Value::as_str).unwrap_or("");
                if parent == self.base.name {
                    continue;
                }
                let found = ctx.store.find(
                    Self::DOCTYPE,
                    &[
                        ("name", Value::from(parent)),
                        ("code_list", Value::from(code_list.as_str())),
                    ],
                )?;
                if let Some(other) = found.first() {
                    let code = other.get("common_code").and_then(Value::as_str).unwrap_or(parent);
                    return Err(Error::validation(format!(
                        "{doctype} {name} is already linked to Common Code {code}."
                    )));
                }
            }
        }
        Ok(())
    }
}
