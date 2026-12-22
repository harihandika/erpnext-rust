//! Pencarian Link field (FRM-06-003): `search_link`/`search_widget` dari `frappe/desk/search.py`, beserta
//! registri query kustom (`standard_queries` dan argumen `query`).
//!
//! Belum: DocType terjemahan, gambar (`include_image`), dan `has_permission` "select".

use frappe_meta::serde::{Deserialize, Serialize};
use frappe_meta::serde_json::{self, Value};
use frappe_meta::{DocType, FieldType};

use crate::context::{Ctx, Registry};
use crate::method::Method;
use crate::query::{self, Filter, ListQuery};
use crate::{Error, Result, Row};

/// `PAGE_LENGTH_FOR_LINK_VALIDATION`: batas bila `page_length` 0.
const MAX_PAGE_LENGTH: usize = 25_000;

/// Argumen `search_link`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(crate = "frappe_meta::serde", default)]
pub struct SearchArgs {
    /// DocType yang dicari.
    pub doctype: String,
    /// Teks ketikan pengguna.
    pub txt: String,
    /// Path query kustom terdaftar ([`Registry::search_query`]).
    pub query: Option<String>,
    /// Filter tambahan: dict atau list, boleh berupa teks JSON.
    pub filters: Option<Value>,
    /// Jumlah hasil (bawaan 10; 0 berarti semua).
    pub page_length: Option<Value>,
    /// Baris yang dilewati.
    pub start: Option<Value>,
    /// Field tambahan yang ikut diambil.
    pub searchfield: Option<String>,
    /// DocType form pemanggil.
    pub reference_doctype: Option<String>,
    /// Field Link pemanggil.
    pub link_fieldname: Option<String>,
    /// Lewati User Permission; hanya dipenuhi bila field pemanggil mengizinkan.
    pub ignore_user_permissions: Option<Value>,
}

/// Satu baris dropdown.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(crate = "frappe_meta::serde")]
pub struct LinkResult {
    /// Nama dokumen.
    pub value: String,
    /// Field pencarian lain, dipisah koma.
    pub description: String,
    /// Judul atau nama.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// Query kustom: baris hasil, kolom pertama = nama dokumen (bentuk `as_list` Python).
pub type SearchQuery = fn(&mut Ctx<'_>, &SearchArgs) -> Result<Vec<Vec<Value>>>;

fn flag(meta: &DocType, key: &str) -> bool {
    meta.extra.get(key).is_some_and(|v| crate::num::cint(v, 0) != 0)
}

fn text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn search_field_names(meta: &DocType) -> impl Iterator<Item = &str> {
    meta.search_fields
        .as_deref()
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|f| !f.is_empty())
}

fn filters(doctype: &str, value: Option<&Value>) -> Result<(Vec<Filter>, bool)> {
    let mut value = match value {
        None | Some(Value::Null) => return Ok((Vec::new(), false)),
        Some(Value::String(s)) if s.trim().is_empty() => return Ok((Vec::new(), false)),
        Some(Value::String(s)) => serde_json::from_str(s)?,
        Some(v) => v.clone(),
    };
    let include_disabled = value
        .as_object_mut()
        .and_then(|m| m.remove("include_disabled"))
        .is_some_and(|v| crate::num::cint(&v, 0) == 1);
    Ok((query::filters_from_json(doctype, &value)?, include_disabled))
}

/// `validate_ignore_user_permissions`: field `link_fieldname` di form (atau tabel anaknya) harus Link ke
/// `doctype` dengan `ignore_user_permissions`.
fn may_ignore_user_permissions(ctx: &Ctx<'_>, args: &SearchArgs) -> bool {
    let (Some(form), Some(field)) = (&args.reference_doctype, &args.link_fieldname) else {
        return false;
    };
    let Ok(meta) = ctx.registry.get(form) else {
        return false;
    };
    let children = meta
        .table_fields()
        .filter_map(|(_, child)| ctx.registry.get(child).ok());
    std::iter::once(meta).chain(children).any(|m| {
        m.fields.iter().any(|f| {
            f.fieldname == *field
                && f.ignore_user_permissions
                && !f.read_only
                && !f.hidden
                && (f.fieldtype == FieldType::DynamicLink || f.options.as_deref() == Some(&args.doctype))
        })
    })
}

fn default_search(
    ctx: &mut Ctx<'_>,
    args: &SearchArgs,
    start: usize,
    page: usize,
) -> Result<Vec<Vec<Value>>> {
    let meta = ctx.doctype(&args.doctype)?;
    let txt = args.txt.trim();
    let (mut filters, include_disabled) = filters(&args.doctype, args.filters.as_ref())?;
    let field = |name: &str| meta.fields.iter().find(|f| f.fieldname == name);

    let searchable = |f: &str| {
        f == "name"
            || field(f).is_some_and(|m| {
                matches!(
                    m.fieldtype,
                    FieldType::Autocomplete
                        | FieldType::Data
                        | FieldType::Text
                        | FieldType::SmallText
                        | FieldType::LongText
                        | FieldType::Link
                        | FieldType::Select
                        | FieldType::ReadOnly
                        | FieldType::TextEditor
                )
            })
    };
    let mut or_filters = Vec::new();
    if !txt.is_empty() {
        let candidates = std::iter::once("name")
            .chain(meta.title_field.as_deref())
            .chain(search_field_names(meta));
        for f in candidates.filter(|f| searchable(f)) {
            or_filters.push(Filter::new(f, "like", format!("%{txt}%")));
        }
    }
    if !include_disabled {
        for (name, value, op) in [("enabled", 1, "="), ("disabled", 1, "!=")] {
            if field(name).is_some_and(|f| f.fieldtype == FieldType::Check) {
                filters.push(Filter::new(name, op, value));
            }
        }
    }

    // `get_std_fields_list`, lalu judul sebagai label sesudah nama.
    let mut fields: Vec<String> = vec!["name".into()];
    let extra = meta
        .title_field
        .as_deref()
        .into_iter()
        .chain(args.searchfield.as_deref())
        .chain(search_field_names(meta));
    for f in extra {
        if !fields.iter().any(|x| x == f) {
            fields.push(f.to_string());
        }
    }
    if let Some(title) = meta
        .title_field
        .as_deref()
        .filter(|_| flag(meta, "show_title_field_in_link"))
    {
        fields.insert(1, format!("{title} as label"));
    }

    // `Row` tidak menjaga urutan kolom, jadi hasil disusun ulang menurut urutan field yang diminta.
    let columns: Vec<String> = fields
        .iter()
        .map(|f| f.rsplit(" as ").next().unwrap_or(f).to_string())
        .collect();
    let sort = meta.sort_field.clone().unwrap_or_else(|| "creation".to_string());
    let sort = if sort.contains(' ') || sort.contains(',') {
        sort
    } else {
        format!("{sort} {}", meta.sort_order.as_deref().unwrap_or("desc"))
    };
    let query = ListQuery {
        fields,
        filters,
        or_filters,
        order_by: Some(format!("idx desc, {sort}, name asc")),
        // Dengan teks, urutan relevansi dihitung di sini sebelum halaman dipotong.
        limit_start: if txt.is_empty() { start } else { 0 },
        limit: txt.is_empty().then_some(page),
        lock: None,
    };
    let mut rows: Vec<Row> = query::get_list(ctx, &args.doctype, &query)?;
    if !txt.is_empty() {
        let needle = txt.replace(['%', '@'], "").to_lowercase();
        // `1 / LOCATE(txt, name)`: kecocokan lebih awal di nama lebih dulu, tanpa kecocokan paling akhir.
        rows.sort_by_key(|r| {
            let name = r.get("name").map(text).unwrap_or_default().to_lowercase();
            name.find(&needle).unwrap_or(usize::MAX)
        });
        rows = query::page(rows, start, Some(page));
        rows.sort_by_key(|r| {
            let name = r.get("name").map(text).unwrap_or_default();
            (!name.to_lowercase().starts_with(&needle), name)
        });
    }
    Ok(rows
        .iter()
        .map(|r| columns.iter().filter_map(|c| r.get(c).cloned()).collect())
        .collect())
}

fn unique_join(parts: &[Value]) -> String {
    let mut seen: Vec<String> = Vec::new();
    for p in parts.iter().map(text).filter(|p| !p.is_empty() && p != "0") {
        if !seen.contains(&p) {
            seen.push(p);
        }
    }
    seen.join(", ")
}

/// `build_for_autosuggest`.
fn autosuggest(meta: &DocType, rows: Vec<Vec<Value>>) -> Vec<LinkResult> {
    let titled = flag(meta, "show_title_field_in_link");
    let random_id = meta
        .autoname
        .as_deref()
        .is_some_and(|a| a.eq_ignore_ascii_case("hash") || a.eq_ignore_ascii_case("uuid"));
    rows.into_iter()
        .filter_map(|mut item| {
            let value = text(item.first()?);
            if !titled {
                return Some(LinkResult {
                    description: unique_join(&item[1..]),
                    label: Some(value.clone()),
                    value,
                });
            }
            if item.len() == 1 {
                item.push(Value::from(value.clone()));
            }
            let label = text(&item[1]);
            item[1] = Value::from(value.clone());
            if item.len() >= 3 && text(&item[2]) == label {
                item.remove(2);
            }
            if random_id {
                let id = item.remove(1);
                item.push(id);
            }
            Some(LinkResult {
                description: unique_join(&item[1..]),
                label: (!label.is_empty()).then_some(label),
                value,
            })
        })
        .collect()
}

/// `frappe.desk.search.search_link`.
pub fn search_link(ctx: &mut Ctx<'_>, args: SearchArgs) -> Result<Vec<LinkResult>> {
    if !ctx.registry.has(&args.doctype) {
        return Ok(Vec::new());
    }
    if let Some(f) = &args.searchfield {
        if !f.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(Error::validation_kind(
                "DataError",
                format!("Invalid Search Field {f}"),
            ));
        }
    }
    let int = |v: &Option<Value>, default: i64| {
        v.as_ref()
            .map_or(default, |v| crate::num::cint(v, default))
            .max(0)
    };
    let start = usize::try_from(int(&args.start, 0)).unwrap_or(0);
    let page = match usize::try_from(int(&args.page_length, 10)).unwrap_or(0) {
        0 => MAX_PAGE_LENGTH,
        n => n,
    };
    let ignore = args
        .ignore_user_permissions
        .as_ref()
        .is_some_and(|v| v.as_bool().unwrap_or(false) || crate::num::cint(v, 0) != 0)
        && may_ignore_user_permissions(ctx, &args);

    let meta = ctx.doctype(&args.doctype)?;
    let custom = match &args.query {
        Some(path) if !path.is_empty() => Some(
            ctx.registry
                .query_function(path)
                .ok_or_else(|| Error::not_found("Method", path))?,
        ),
        _ => ctx.registry.standard_query_for(&args.doctype),
    };
    let run = |ctx: &mut Ctx<'_>| match custom {
        Some(f) => f(ctx, &args),
        None => default_search(ctx, &args, start, page),
    };
    let rows = ctx.with_flags(|f| f.ignore_user_permissions = ignore, run)?;
    Ok(autosuggest(meta, rows))
}

/// Mendaftarkan `/api/method/frappe.desk.search.search_link`.
pub fn register(reg: &mut Registry) {
    reg.whitelist(
        "frappe.desk.search.search_link",
        Method::new(search_link).allow_website_user(),
    );
}
