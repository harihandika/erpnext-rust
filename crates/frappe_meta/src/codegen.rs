//! Codegen struct Rust dari DocType (FRM-02-002).
//!
//! Dipakai dari `build.rs` crate ERP: baca file JSON DocType, panggil [`generate`], tulis hasilnya ke
//! `OUT_DIR`, lalu `include!` di `lib.rs`. Kode hasil hanya bergantung pada `frappe_meta` (serde, chrono,
//! rust_decimal, dan serde_json di-re-export dari sini).
//!
//! Aturan pemetaan tipe:
//!
//! | Tipe Frappe | Tipe Rust |
//! |---|---|
//! | Check | `bool` (ditulis `0`/`1`) |
//! | Int, Long Int | `i64` |
//! | Float, Currency, Percent, Duration, Rating | `Decimal` |
//! | Date / Datetime / Time | `Option<NaiveDate>` / `Option<NaiveDateTime>` / `Option<NaiveTime>` |
//! | JSON | `Option<serde_json::Value>` |
//! | Table, Table MultiSelect | `Vec<StructAnak>` |
//! | tipe teks lain (Data, Link, Select, Text, ...) | `Option<String>` |
//! | tata letak (Section Break, HTML, Button, ...) | tidak dibuat |

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;

use crate::doctype::{DocField, DocType};
use crate::fieldtype::FieldType;

/// Kolom yang sudah ada di [`crate::DocBase`] / [`crate::ChildBase`] atau kolom internal Frappe.
const RESERVED_FIELDS: &[&str] = &[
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
    "_user_tags",
    "_assign",
    "_liked_by",
    "_seen",
    "_comments",
    "base",
    "child",
    "extra",
];

const KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "dyn", "else", "enum", "extern", "false", "fn",
    "for", "gen", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return",
    "static", "struct", "trait", "true", "type", "unsafe", "use", "where", "while", "abstract", "become",
    "box", "do", "final", "macro", "override", "priv", "try", "typeof", "unsized", "virtual", "yield",
];
const NON_RAW_KEYWORDS: &[&str] = &["crate", "self", "Self", "super", "_"];

/// Nama struct untuk DocType: `Quality Goal` -> `QualityGoal`, `POS Invoice` -> `PosInvoice`.
pub fn struct_name(doctype: &str) -> String {
    let mut out = String::new();
    for word in doctype
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        let all_upper = word.len() > 1 && word.chars().all(|c| !c.is_ascii_lowercase());
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            out.push(first.to_ascii_uppercase());
            if all_upper {
                out.extend(chars.map(|c| c.to_ascii_lowercase()));
            } else {
                out.extend(chars);
            }
        }
    }
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert_str(0, "Dt");
    }
    out
}

/// Identifier field yang valid di Rust. Kata kunci memakai raw identifier (`r#type`).
pub fn field_ident(fieldname: &str) -> String {
    let mut s: String = fieldname
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() || s.starts_with(|c: char| c.is_ascii_digit()) {
        s.insert(0, '_');
    }
    if NON_RAW_KEYWORDS.contains(&s.as_str()) {
        s.push('_');
    } else if KEYWORDS.contains(&s.as_str()) {
        s.insert_str(0, "r#");
    }
    s
}

fn rust_literal(text: &str) -> String {
    format!("{text:?}")
}

struct FieldCode {
    ty: String,
    serde: String,
}

fn field_code(field: &DocField, children: &BTreeMap<&str, String>) -> Option<FieldCode> {
    let opt_string = || FieldCode {
        ty: "Option<String>".into(),
        serde: "default, with = \"::frappe_meta::value::opt_string\"".into(),
    };
    let code = match &field.fieldtype {
        FieldType::Check => FieldCode {
            ty: "bool".into(),
            serde: "default, with = \"::frappe_meta::value::bool_int\"".into(),
        },
        FieldType::Int | FieldType::LongInt => FieldCode {
            ty: "i64".into(),
            serde: "default, with = \"::frappe_meta::value::int\"".into(),
        },
        FieldType::Float
        | FieldType::Currency
        | FieldType::Percent
        | FieldType::Duration
        | FieldType::Rating => FieldCode {
            ty: "::frappe_meta::rust_decimal::Decimal".into(),
            serde: "default, with = \"::frappe_meta::value::decimal\"".into(),
        },
        FieldType::Date => FieldCode {
            ty: "Option<::frappe_meta::chrono::NaiveDate>".into(),
            serde: "default, with = \"::frappe_meta::value::opt_date\"".into(),
        },
        FieldType::Datetime => FieldCode {
            ty: "Option<::frappe_meta::chrono::NaiveDateTime>".into(),
            serde: "default, with = \"::frappe_meta::value::opt_datetime\"".into(),
        },
        FieldType::Time => FieldCode {
            ty: "Option<::frappe_meta::chrono::NaiveTime>".into(),
            serde: "default, with = \"::frappe_meta::value::opt_time\"".into(),
        },
        FieldType::Json => FieldCode {
            ty: "Option<::frappe_meta::serde_json::Value>".into(),
            serde: "default".into(),
        },
        FieldType::Table | FieldType::TableMultiSelect => {
            let child = field.options.as_deref().and_then(|o| children.get(o));
            FieldCode {
                ty: match child {
                    Some(name) => format!("Vec<{name}>"),
                    None => "Vec<::frappe_meta::serde_json::Value>".into(),
                },
                serde: "default".into(),
            }
        }
        ft if ft.is_no_value() => return None,
        FieldType::Other(_) => return None,
        _ => opt_string(),
    };
    Some(code)
}

fn field_doc(field: &DocField, children: &BTreeMap<&str, String>) -> String {
    let mut doc = field.label.clone().unwrap_or_else(|| field.fieldname.clone());
    let _ = write!(doc, " ({}", field.fieldtype);
    match (&field.fieldtype, field.options.as_deref()) {
        (FieldType::Link | FieldType::DynamicLink, Some(o)) => {
            let _ = write!(doc, " -> {o}");
        }
        (FieldType::Table | FieldType::TableMultiSelect, Some(o)) => {
            if !children.contains_key(o) {
                let _ = write!(doc, " -> {o}, DocType anak tidak ada di set codegen ini");
            }
        }
        (FieldType::Select, Some(o)) => {
            let opts: Vec<&str> = o.lines().map(str::trim).filter(|s| !s.is_empty()).collect();
            let _ = write!(doc, ": {}", opts.join(", "));
        }
        _ => {}
    }
    doc.push(')');
    if field.reqd {
        doc.push_str(", wajib");
    }
    doc
}

/// Membangkitkan kode Rust untuk sekumpulan DocType.
///
/// Child table yang dirujuk lewat field Table dibuatkan tipe bila DocType anaknya ada di `doctypes`.
/// Urutan output deterministik (berdasarkan nama DocType).
pub fn generate(doctypes: &[DocType]) -> String {
    let mut sorted: Vec<&DocType> = doctypes.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));

    let mut names: BTreeMap<&str, String> = BTreeMap::new();
    let mut used = HashSet::new();
    for dt in &sorted {
        let base = struct_name(&dt.name);
        let mut candidate = base.clone();
        let mut n = 2;
        while !used.insert(candidate.clone()) {
            candidate = format!("{base}{n}");
            n += 1;
        }
        names.insert(dt.name.as_str(), candidate);
    }
    let children: BTreeMap<&str, String> = sorted
        .iter()
        .filter(|dt| dt.istable)
        .map(|dt| (dt.name.as_str(), names[dt.name.as_str()].clone()))
        .collect();

    let mut out = String::new();
    out.push_str("// @generated oleh frappe_meta::codegen dari JSON DocType. Jangan diedit manual.\n\n");
    for dt in &sorted {
        let sname = &names[dt.name.as_str()];
        let kind = if dt.istable {
            "child table"
        } else if dt.issingle {
            "single"
        } else if dt.is_submittable {
            "submittable"
        } else if dt.is_tree {
            "tree"
        } else {
            "master"
        };
        let _ = writeln!(
            out,
            "#[doc = {}]",
            rust_literal(&format!("DocType `{}` ({kind}, modul {}).", dt.name, dt.module))
        );
        out.push_str(
            "#[derive(Debug, Clone, Default, PartialEq, ::frappe_meta::serde::Serialize, ::frappe_meta::serde::Deserialize)]\n",
        );
        out.push_str("#[serde(crate = \"::frappe_meta::serde\")]\n");
        let _ = writeln!(out, "pub struct {sname} {{");
        out.push_str(
            "    /// Kolom standar dokumen.\n    #[serde(flatten)]\n    pub base: ::frappe_meta::DocBase,\n",
        );
        if dt.istable {
            out.push_str("    /// Kolom standar child table.\n    #[serde(flatten)]\n    pub child: ::frappe_meta::ChildBase,\n");
        }
        let mut seen = HashSet::new();
        let mut idents = HashSet::new();
        for field in &dt.fields {
            if field.fieldname.is_empty() || RESERVED_FIELDS.contains(&field.fieldname.as_str()) {
                continue;
            }
            if !seen.insert(field.fieldname.as_str()) {
                continue;
            }
            let Some(code) = field_code(field, &children) else {
                continue;
            };
            let mut ident = field_ident(&field.fieldname);
            while !idents.insert(ident.clone()) {
                ident.push('_');
            }
            let plain = ident.trim_start_matches("r#");
            let rename = if plain == field.fieldname {
                String::new()
            } else {
                format!(", rename = {}", rust_literal(&field.fieldname))
            };
            let _ = writeln!(out, "    #[doc = {}]", rust_literal(&field_doc(field, &children)));
            let _ = writeln!(out, "    #[serde({}{rename})]", code.serde);
            let _ = writeln!(out, "    pub {ident}: {},", code.ty);
        }
        out.push_str(
            "    /// Kolom lain (Custom Field, kolom opsional seperti `_user_tags`) agar tidak hilang saat disimpan.\n    \
             #[serde(flatten)]\n    pub extra: ::frappe_meta::serde_json::Map<String, ::frappe_meta::serde_json::Value>,\n",
        );
        out.push_str("}\n\n");
        let _ = writeln!(out, "impl ::frappe_meta::DocTypeInfo for {sname} {{");
        let _ = writeln!(
            out,
            "    const DOCTYPE: &'static str = {};",
            rust_literal(&dt.name)
        );
        let _ = writeln!(
            out,
            "    const MODULE: &'static str = {};",
            rust_literal(&dt.module)
        );
        let _ = writeln!(out, "    const IS_CHILD: bool = {};", dt.istable);
        let _ = writeln!(out, "    const IS_SINGLE: bool = {};", dt.issingle);
        let _ = writeln!(out, "    const IS_SUBMITTABLE: bool = {};", dt.is_submittable);
        let _ = writeln!(out, "    const IS_TREE: bool = {};", dt.is_tree);
        out.push_str("    fn base(&self) -> &::frappe_meta::DocBase {\n        &self.base\n    }\n");
        out.push_str(
            "    fn base_mut(&mut self) -> &mut ::frappe_meta::DocBase {\n        &mut self.base\n    }\n",
        );
        out.push_str("}\n\n");
    }
    out.push_str("/// Nama semua DocType yang dibangkitkan di modul ini.\n");
    out.push_str("pub const DOCTYPES: &[&str] = &[\n");
    for dt in &sorted {
        let _ = writeln!(out, "    {},", rust_literal(&dt.name));
    }
    out.push_str("];\n");
    out
}

/// Langkah standar `build.rs` crate ERP: baca semua `*.json` di `<crate>/doctypes/`, bangkitkan struct,
/// dan tulis ke `$OUT_DIR/doctypes.rs`. Di `lib.rs`:
///
/// ```ignore
/// include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
/// ```
///
/// Mengembalikan jumlah DocType yang dibangkitkan.
pub fn run_build_script() -> Result<usize, crate::MetaError> {
    use std::path::PathBuf;

    let env = |key: &str| {
        std::env::var(key).map_err(|_| {
            crate::MetaError::Invalid(format!("variabel {key} tidak ada; panggil dari build.rs"))
        })
    };
    let dir = PathBuf::from(env("CARGO_MANIFEST_DIR")?).join("doctypes");
    println!("cargo::rerun-if-changed={}", dir.display());
    let entries = std::fs::read_dir(&dir).map_err(|e| crate::MetaError::Io(dir.display().to_string(), e))?;
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    paths.sort();
    let mut doctypes = Vec::with_capacity(paths.len());
    for p in &paths {
        println!("cargo::rerun-if-changed={}", p.display());
        doctypes.push(DocType::from_path(p)?);
    }
    let mut code = generate(&doctypes);
    code.push_str("\n/// JSON DocType modul ini, untuk didaftarkan ke registri metadata saat startup.\n");
    code.push_str("pub const DOCTYPE_JSON: &[&str] = &[\n");
    for p in &paths {
        let _ = writeln!(
            code,
            "    include_str!({}),",
            rust_literal(&p.display().to_string())
        );
    }
    code.push_str("];\n");
    let out = PathBuf::from(env("OUT_DIR")?).join("doctypes.rs");
    std::fs::write(&out, code).map_err(|e| crate::MetaError::Io(out.display().to_string(), e))?;
    Ok(doctypes.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn struct_names() {
        assert_eq!(struct_name("Quality Goal"), "QualityGoal");
        assert_eq!(struct_name("POS Invoice"), "PosInvoice");
        assert_eq!(struct_name("UOM Conversion Factor"), "UomConversionFactor");
        assert_eq!(struct_name("Stock Entry (Detail)"), "StockEntryDetail");
        assert_eq!(struct_name("3D Model"), "Dt3dModel");
    }

    #[test]
    fn field_idents() {
        assert_eq!(field_ident("customer_name"), "customer_name");
        assert_eq!(field_ident("type"), "r#type");
        assert_eq!(field_ident("self"), "self_");
        assert_eq!(field_ident("2nd"), "_2nd");
        assert_eq!(field_ident("Weird-Name"), "weird_name");
    }

    #[test]
    fn generates_parent_and_child() {
        let parent = DocType::from_json(
            r#"{"name": "Quality Goal", "module": "Quality Management", "fields": [
                {"fieldname": "goal", "fieldtype": "Data", "label": "Goal", "reqd": 1},
                {"fieldname": "sb", "fieldtype": "Section Break"},
                {"fieldname": "type", "fieldtype": "Select", "options": "A\nB"},
                {"fieldname": "objectives", "fieldtype": "Table", "options": "Quality Goal Objective"},
                {"fieldname": "name", "fieldtype": "Data"}
            ]}"#,
        )
        .expect("parent");
        let child = DocType::from_json(
            r#"{"name": "Quality Goal Objective", "module": "Quality Management", "istable": 1, "fields": [
                {"fieldname": "objective", "fieldtype": "Text"}, {"fieldname": "target", "fieldtype": "Float"}
            ]}"#,
        )
        .expect("child");
        let code = generate(&[parent, child]);
        assert!(code.contains("pub struct QualityGoal {"));
        assert!(code.contains("pub objectives: Vec<QualityGoalObjective>,"));
        assert!(code.contains("pub r#type: Option<String>,"));
        assert!(!code.contains("pub sb:"), "layout fields are skipped");
        assert!(
            !code.contains("pub name: Option<String>"),
            "reserved fields come from DocBase"
        );
        assert!(code.contains("pub child: ::frappe_meta::ChildBase,"));
        syn::parse_file(&code).expect("generated code is valid Rust");
    }
}
