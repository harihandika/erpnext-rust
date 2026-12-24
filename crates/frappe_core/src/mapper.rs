//! Membuat dokumen baru dari dokumen lain (`frappe.model.mapper.get_mapped_doc`).
//!
//! Dokumen berbentuk [`Row`] (JSON). Hasilnya belum disimpan: pemanggil menambah nilai sendiri (`postprocess`
//! tingkat dokumen di Python), lalu mengembalikannya ke klien atau menyimpannya.
//!
//! ```ignore
//! let mut maps = [
//!     TableMap::new("Quotation", "Sales Order").require("docstatus", 1),
//!     TableMap::new("Quotation Item", "Sales Order Item").fields(&[("name", "quotation_item")]),
//! ];
//! let mapped = get_mapped_doc(ctx, "Quotation", name, &mut maps, None)?;
//! ```
//!
//! Beda dengan Python: `selected_children`, `on_parent`, `before_mapping`/`after_mapping` tidak ada.

use std::fmt;

use frappe_meta::{DocType, FieldType};
use serde_json::Value;

use crate::permissions::{self, Perm};
use crate::{Ctx, Error, Result, Row, store};

/// Kolom standar yang tidak pernah disalin (`default_fields` + `child_table_fields`).
const NO_MAP: &[&str] = &[
    "doctype",
    "name",
    "owner",
    "creation",
    "modified",
    "modified_by",
    "docstatus",
    "idx",
    "parent",
    "parentfield",
    "parenttype",
];

/// Saringan baris sumber.
pub type Condition<'a> = Box<dyn Fn(&Row) -> bool + 'a>;

/// Dipanggil sesudah satu baris anak dipetakan: `(ctx, baris sumber, baris tujuan, dokumen sumber)`.
pub type Postprocess<'a> = Box<dyn FnMut(&mut Ctx<'_>, &Row, &mut Row, &Row) -> Result<()> + 'a>;

/// Pemetaan satu DocType sumber ke DocType tujuan (satu entri `table_maps`).
pub struct TableMap<'a> {
    source: &'a str,
    target: &'a str,
    field_map: &'a [(&'a str, &'a str)],
    field_no_map: &'a [&'a str],
    validation: Vec<(&'a str, Value)>,
    condition: Option<Condition<'a>>,
    postprocess: Option<Postprocess<'a>>,
    add_if_empty: bool,
}

impl fmt::Debug for TableMap<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TableMap")
            .field("source", &self.source)
            .field("target", &self.target)
            .finish_non_exhaustive()
    }
}

impl<'a> TableMap<'a> {
    /// Peta `source` ke `target`: field bernama sama disalin.
    pub fn new(source: &'a str, target: &'a str) -> Self {
        Self {
            source,
            target,
            field_map: &[],
            field_no_map: &[],
            validation: Vec::new(),
            condition: None,
            postprocess: None,
            add_if_empty: false,
        }
    }

    /// `field_map`: `(field sumber, field tujuan)`.
    #[must_use]
    pub fn fields(mut self, field_map: &'a [(&'a str, &'a str)]) -> Self {
        self.field_map = field_map;
        self
    }

    /// `field_no_map`: field yang tidak disalin.
    #[must_use]
    pub fn skip(mut self, field_no_map: &'a [&'a str]) -> Self {
        self.field_no_map = field_no_map;
        self
    }

    /// `validation: {field: ["=", value]}`.
    #[must_use]
    pub fn require(mut self, field: &'a str, value: impl Into<Value>) -> Self {
        self.validation.push((field, value.into()));
        self
    }

    /// `condition`: hanya baris yang memenuhi.
    #[must_use]
    pub fn when(mut self, condition: impl Fn(&Row) -> bool + 'a) -> Self {
        self.condition = Some(Box::new(condition));
        self
    }

    /// `postprocess` baris anak.
    #[must_use]
    pub fn then(
        mut self,
        postprocess: impl FnMut(&mut Ctx<'_>, &Row, &mut Row, &Row) -> Result<()> + 'a,
    ) -> Self {
        self.postprocess = Some(Box::new(postprocess));
        self
    }

    /// `add_if_empty`: baris hanya ditambahkan bila tabel tujuan masih kosong.
    #[must_use]
    pub fn add_if_empty(mut self) -> Self {
        self.add_if_empty = true;
        self
    }
}

/// Hasil [`get_mapped_doc`].
#[derive(Debug)]
pub struct Mapped {
    /// Dokumen sumber beserta baris anaknya.
    pub source: Row,
    /// Dokumen tujuan yang belum disimpan.
    pub target: Row,
}

/// Dokumen baru `doctype` berisi nilai default (`frappe.new_doc`), dengan `doctype` dan `__islocal`.
pub fn new_row(ctx: &Ctx<'_>, doctype: &str) -> Result<Row> {
    let mut row = Row::new();
    crate::document::apply_defaults(ctx, ctx.doctype(doctype)?, &mut row)?;
    row.insert("doctype".into(), Value::from(doctype));
    row.insert("__islocal".into(), Value::from(1));
    Ok(row)
}

/// `get_mapped_doc(source_doctype, source_name, maps, target)`: butuh izin baca sumber dan buat tujuan.
/// `maps` harus memuat entri untuk `source_doctype`.
pub fn get_mapped_doc(
    ctx: &mut Ctx<'_>,
    source_doctype: &str,
    source_name: &str,
    maps: &mut [TableMap<'_>],
    target: Option<Row>,
) -> Result<Mapped> {
    let registry = ctx.registry;
    let source_meta = registry.get(source_doctype)?;
    let source = crate::document::load(ctx, source_meta, source_name)?
        .ok_or_else(|| Error::not_found(source_doctype, source_name))?;
    permissions::check(ctx, source_doctype, Perm::Read, Some(&source))?;

    let Some(parent_map) = maps.iter().position(|m| m.source == source_doctype) else {
        return Err(Error::validation(format!("No mapping for {source_doctype}")));
    };
    let target_doctype = maps[parent_map].target;
    let target_meta = registry.get(target_doctype)?;
    let mut target = match target {
        Some(row) => row,
        None => new_row(ctx, target_doctype)?,
    };
    permissions::check(ctx, target_doctype, Perm::Create, Some(&target))?;

    for (field, expected) in &maps[parent_map].validation {
        if text_of(source.get(*field)) != text_of(Some(expected)) {
            return Err(Error::validation(format!(
                "Cannot map because following condition fails: {field}={}",
                text_of(Some(expected))
            )));
        }
    }
    map_fields(
        ctx,
        (source_meta, &source),
        (target_meta, &mut target),
        &maps[parent_map],
        None,
    )?;

    for (field, child) in source_meta.table_fields() {
        let explicit = maps.iter().position(|m| m.source == child);
        let target_child = match explicit {
            Some(i) => maps[i].target,
            None => {
                let same = target_meta
                    .field(&field.fieldname)
                    .is_some_and(|t| t.options.as_deref() == Some(child) && !t.no_copy);
                if field.no_copy || !same {
                    continue;
                }
                child
            }
        };
        let Some(target_field) = target_meta
            .table_fields()
            .find(|(_, options)| *options == target_child)
            .map(|(f, _)| f.fieldname.clone())
        else {
            continue;
        };
        let Some(Value::Array(source_rows)) = source.get(&field.fieldname) else {
            continue;
        };
        let existed = target
            .get(&target_field)
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty());
        let child_source_meta = registry.get(child)?;
        let child_target_meta = registry.get(target_child)?;
        let mut mapped = Vec::new();
        for source_row in source_rows.iter().filter_map(Value::as_object) {
            if let Some(i) = explicit {
                let map = &maps[i];
                if map.condition.as_ref().is_some_and(|c| !c(source_row)) || (map.add_if_empty && existed) {
                    continue;
                }
            }
            let mut row = new_row(ctx, target_child)?;
            let parent = Some((source_meta, &source));
            match explicit {
                Some(i) => {
                    map_fields(
                        ctx,
                        (child_source_meta, source_row),
                        (child_target_meta, &mut row),
                        &maps[i],
                        parent,
                    )?;
                    if let Some(postprocess) = maps[i].postprocess.as_mut() {
                        postprocess(ctx, source_row, &mut row, &source)?;
                    }
                }
                None => map_fields(
                    ctx,
                    (child_source_meta, source_row),
                    (child_target_meta, &mut row),
                    &TableMap::new(child, target_child),
                    parent,
                )?,
            }
            mapped.push(row);
        }
        let rows = target
            .entry(target_field.clone())
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Value::Array(rows) = rows {
            for mut row in mapped {
                row.insert("idx".into(), Value::from(rows.len() + 1));
                row.insert("parentfield".into(), Value::from(target_field.as_str()));
                row.insert("parenttype".into(), Value::from(target_doctype));
                rows.push(Value::Object(row));
            }
        }
    }
    Ok(Mapped { source, target })
}

fn text_of(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

fn present(v: Option<&Value>) -> Option<&Value> {
    v.filter(|v| !v.is_null() && v.as_str() != Some(""))
}

/// `map_fields` + `map_fetch_fields`.
fn map_fields(
    ctx: &mut Ctx<'_>,
    (source_meta, source): (&DocType, &Row),
    (target_meta, target): (&DocType, &mut Row),
    map: &TableMap<'_>,
    parent: Option<(&DocType, &Row)>,
) -> Result<()> {
    let no_copy = |name: &str| {
        NO_MAP.contains(&name)
            || map.field_no_map.contains(&name)
            || source_meta
                .field(name)
                .is_some_and(|f| f.no_copy || f.fieldtype.is_table())
    };
    for df in target_meta.value_fields() {
        let name = df.fieldname.as_str();
        if no_copy(name) {
            continue;
        }
        if let Some(v) = present(source.get(name)) {
            target.insert(df.fieldname.clone(), v.clone());
        } else if df.fieldtype == FieldType::Link && present(target.get(name)).is_none() {
            let linked = if df.options.as_deref() == Some(source_meta.name.as_str()) {
                source.get("name")
            } else {
                parent
                    .filter(|(meta, _)| df.options.as_deref() == Some(meta.name.as_str()))
                    .and_then(|(_, row)| row.get("name"))
            };
            if let Some(v) = present(linked) {
                target.insert(df.fieldname.clone(), v.clone());
            }
        }
    }
    for (from, to) in map.field_map {
        if let Some(v) = present(source.get(*from)) {
            target.insert((*to).to_string(), v.clone());
        }
    }

    let registry = ctx.registry;
    for link in &target_meta.fields {
        if link.fieldtype != FieldType::Link {
            continue;
        }
        let Some(value) = present(target.get(&link.fieldname)).map(|v| text_of(Some(v))) else {
            continue;
        };
        let Some(options) = link.options.as_deref().filter(|o| registry.has(o)) else {
            continue;
        };
        let prefix = format!("{}.", link.fieldname);
        let mut linked: Option<Option<Row>> = None;
        for df in &target_meta.fields {
            let Some(source_field) = df.fetch_from.as_deref().and_then(|f| f.strip_prefix(&prefix)) else {
                continue;
            };
            let empty = present(target.get(&df.fieldname)).is_none();
            if (!empty && df.fieldtype != FieldType::ReadOnly) || no_copy(&df.fieldname) {
                continue;
            }
            if linked.is_none() {
                linked = Some(store::get(ctx.store, options, &value)?);
            }
            let fetched = linked
                .as_ref()
                .and_then(Option::as_ref)
                .and_then(|row| present(row.get(source_field)));
            if let Some(v) = fetched {
                target.insert(df.fieldname.clone(), v.clone());
            }
        }
    }
    Ok(())
}
