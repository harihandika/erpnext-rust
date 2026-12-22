//! CRUD generik per DocType untuk `/api/resource/<DocType>` (FRM-06-001). Port dari `frappe/api/v1.py`
//! (`read_doc`, `create_doc`, `update_doc`, `delete_doc`, `document_list`) dan `frappe.client.list_documents`.
//!
//! Hanya DocType yang controller-nya didaftarkan dengan [`Registry::controller`](crate::Registry::controller) yang
//! bisa diakses. DocType lain menghasilkan [`Error::NotFound`], sehingga lapisan HTTP bisa meneruskannya ke Python.
//! Hasil baca selalu disaring menurut `permlevel` ([`permissions::apply_fieldlevel_read_permissions`]).
//!
//! Belum: child table langsung (`insert_child_doc`), `run_method`, `expand`/`expand_links`, `or_filters`,
//! `group_by`, operator filter selain `=`, dan field berupa ekspresi SQL (`count(name)`, alias).

use std::cmp::Ordering;

use frappe_meta::serde_json::{self, Value};
use frappe_meta::{DocType, FieldType};

use crate::conf::truthy;
use crate::document::{self, Controller, from_row, to_row};
use crate::permissions::{self, Perm};
use crate::schema::{CHILD_TABLE_COLUMNS, DEFAULT_COLUMNS, OPTIONAL_COLUMNS, columns};
use crate::store::Row;
use crate::{Ctx, Error, Result, num};

/// Fungsi CRUD untuk satu controller, tanpa tipe generik agar bisa dipilih menurut nama DocType.
#[derive(Debug, Clone, Copy)]
pub struct Resource {
    read: fn(&mut Ctx<'_>, &str) -> Result<Row>,
    insert: fn(&mut Ctx<'_>, Row) -> Result<Row>,
    update: fn(&mut Ctx<'_>, &str, Row) -> Result<Row>,
    delete: fn(&mut Ctx<'_>, &str) -> Result<()>,
}

impl Resource {
    /// Fungsi CRUD untuk controller `T`.
    pub fn of<T: Controller>() -> Resource {
        Resource {
            read: read::<T>,
            insert: insert::<T>,
            update: update::<T>,
            delete: delete::<T>,
        }
    }
}

/// Dokumen seperti yang dikirim Frappe (`Document.__json__` = `as_dict(no_nulls=True)`): field bernilai null tidak
/// ikut, juga di baris anak; `doctype` di dokumen dan baris anak; field `permlevel` yang tidak boleh dibaca dihapus
/// (`copy_with_fieldlevel_read_permissions`). Teks kosong dibaca sebagai null oleh struct DocType, jadi kolom berisi
/// `""` juga tidak ikut (Python mengirim `""`).
fn output<T: Controller>(ctx: &mut Ctx<'_>, doc: &T) -> Result<Row> {
    let meta = ctx.doctype(T::DOCTYPE)?;
    let mut row = to_row(doc)?;
    row.retain(|_, v| !v.is_null());
    row.insert("doctype".into(), Value::from(T::DOCTYPE));
    for (field, child) in meta.table_fields() {
        if let Some(Value::Array(items)) = row.get_mut(&field.fieldname) {
            for item in items.iter_mut().filter_map(Value::as_object_mut) {
                item.retain(|_, v| !v.is_null());
                item.insert("doctype".into(), Value::from(child));
            }
        }
    }
    permissions::apply_fieldlevel_read_permissions(ctx, meta, &mut row)?;
    Ok(row)
}

/// Data permintaan ke struct controller. Tipe nilai yang salah adalah kesalahan pengguna (HTTP 417), bukan 500.
fn doc_from<T: Controller>(row: Row) -> Result<T> {
    from_row(row).map_err(|e| match e {
        Error::Json(e) => Error::validation(e.to_string()),
        e => e,
    })
}

fn read<T: Controller>(ctx: &mut Ctx<'_>, name: &str) -> Result<Row> {
    let doc: T = document::get(ctx, name)?;
    permissions::check_doc(ctx, &doc, Perm::Read)?;
    output(ctx, &doc)
}

fn insert<T: Controller>(ctx: &mut Ctx<'_>, mut data: Row) -> Result<Row> {
    data.remove("doctype");
    let mut doc: T = doc_from(data)?;
    document::insert(ctx, &mut doc)?;
    output(ctx, &doc)
}

fn update<T: Controller>(ctx: &mut Ctx<'_>, name: &str, mut data: Row) -> Result<Row> {
    let doc: T = document::get(ctx, name)?;
    permissions::check_doc(ctx, &doc, Perm::Write)?;
    data.remove("flags");
    data.remove("doctype");
    let mut row = to_row(&doc)?;
    row.extend(data);
    let mut doc: T = doc_from(row)?;
    document::save(ctx, &mut doc)?;
    output(ctx, &doc)
}

fn delete<T: Controller>(ctx: &mut Ctx<'_>, name: &str) -> Result<()> {
    document::delete::<T>(ctx, name)
}

fn resource(ctx: &Ctx<'_>, doctype: &str) -> Result<Resource> {
    ctx.registry
        .resource(doctype)
        .copied()
        .ok_or_else(|| Error::not_found("DocType", doctype))
}

/// `GET /api/resource/<doctype>/<name>` (`frappe.read_doc`): cek permission `read`, lalu disaring `permlevel`.
pub fn read_doc(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Row> {
    (resource(ctx, doctype)?.read)(ctx, name)
}

/// `POST /api/resource/<doctype>`: `frappe.new_doc(doctype, **data).insert()`. `docstatus` 1 langsung submit.
pub fn create_doc(ctx: &mut Ctx<'_>, doctype: &str, data: Row) -> Result<Row> {
    (resource(ctx, doctype)?.insert)(ctx, data)
}

/// `PUT /api/resource/<doctype>/<name>`: cek permission `write`, `doc.update(data)`, lalu `doc.save()`. Kunci `flags`
/// diabaikan; tabel anak di `data` mengganti seluruh baris anak.
pub fn update_doc(ctx: &mut Ctx<'_>, doctype: &str, name: &str, data: Row) -> Result<Row> {
    (resource(ctx, doctype)?.update)(ctx, name, data)
}

/// `DELETE /api/resource/<doctype>/<name>` (`frappe.client.delete_doc`).
pub fn delete_doc(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<()> {
    (resource(ctx, doctype)?.delete)(ctx, name)
}

/// Argumen `GET /api/resource/<doctype>` (`frappe.client.list_documents`).
#[derive(Debug, Clone, PartialEq)]
pub struct ListArgs {
    /// Field yang dikembalikan; `*` berarti semua kolom. Bawaan `["name"]`.
    pub fields: Vec<String>,
    /// Filter kesamaan `(field, nilai)`.
    pub filters: Vec<(String, Value)>,
    /// `field [asc|desc], ...`; `None` memakai `sort_field`/`sort_order` DocType.
    pub order_by: Option<String>,
    /// Baris yang dilewati.
    pub limit_start: usize,
    /// Jumlah baris maksimum; 0 berarti tanpa batas. Bawaan 20.
    pub limit_page_length: usize,
    /// `false`: setiap baris berupa daftar nilai sesuai urutan `fields`.
    pub as_dict: bool,
}

impl Default for ListArgs {
    fn default() -> Self {
        ListArgs {
            fields: vec!["name".into()],
            filters: Vec::new(),
            order_by: None,
            limit_start: 0,
            limit_page_length: 20,
            as_dict: true,
        }
    }
}

/// `sbool`: teks `"false"`/`"0"` (huruf besar-kecil bebas) dan teks kosong bernilai salah; nilai lain menurut
/// truthiness Python.
fn sbool(value: &Value) -> bool {
    match value {
        Value::String(s) => !matches!(s.to_lowercase().as_str(), "false" | "0" | ""),
        other => truthy(other),
    }
}

fn count(value: &Value) -> usize {
    usize::try_from(num::cint(value, 0)).unwrap_or(0)
}

/// `frappe.parse_json`: teks JSON diurai, teks lain tetap teks, nilai yang sudah JSON tidak diubah.
fn parse_json(value: &Value) -> Value {
    match value {
        Value::String(s) => serde_json::from_str(s).unwrap_or_else(|_| value.clone()),
        other => other.clone(),
    }
}

/// `if frappe.form_dict.get(key)`: nilai kosong, nol, atau null dianggap tidak ada.
fn present<'r>(form: &'r Row, key: &str) -> Option<&'r Value> {
    form.get(key).filter(|v| truthy(v))
}

impl ListArgs {
    /// Dari `frappe.form_dict` (parameter query atau body JSON), seperti `document_list`: `fields` dan `filters`
    /// berupa JSON atau teks JSON, `limit` atau `limit_page_length` (bawaan 20), `limit_start`, `order_by`, dan
    /// `as_dict`. Parameter lain (mis. `sid`) diabaikan.
    pub fn from_form(doctype: &str, form: &Row) -> Result<ListArgs> {
        let mut args = ListArgs::default();
        let get = |key: &str| present(form, key);
        if let Some(fields) = get("fields") {
            args.fields = match parse_json(fields) {
                Value::Array(items) => items
                    .iter()
                    .map(|f| {
                        f.as_str()
                            .map(str::to_string)
                            .ok_or_else(|| Error::validation(format!("Invalid field: {f}")))
                    })
                    .collect::<Result<_>>()?,
                Value::String(s) => s.split(',').map(|f| f.trim().to_string()).collect(),
                other => return Err(Error::validation(format!("Invalid fields: {other}"))),
            };
        }
        if let Some(filters) = get("filters") {
            args.filters = parse_filters(doctype, &parse_json(filters))?;
        }
        if let Some(page) = get("limit").or_else(|| get("limit_page_length")) {
            args.limit_page_length = count(page);
        }
        if let Some(start) = form.get("limit_start") {
            args.limit_start = count(start);
        }
        args.order_by = form
            .get("order_by")
            .and_then(Value::as_str)
            .filter(|o| !o.trim().is_empty())
            .map(str::to_string);
        if let Some(as_dict) = form.get("as_dict") {
            args.as_dict = sbool(as_dict);
        }
        Ok(args)
    }
}

/// Filter `frappe.get_list` yang didukung: `{"field": nilai}`, `{"field": ["=", nilai]}`, `[["field", "=", nilai]]`,
/// dan `[["<doctype>", "field", "=", nilai]]`.
pub fn parse_filters(doctype: &str, filters: &Value) -> Result<Vec<(String, Value)>> {
    let equal = |field: &str, op: &Value, value: &Value| match op.as_str() {
        Some("=") => Ok((field.to_string(), value.clone())),
        _ => Err(Error::validation(format!(
            "Operator filter {op} belum didukung di Rust"
        ))),
    };
    match filters {
        Value::Null => Ok(Vec::new()),
        Value::Object(map) => map
            .iter()
            .map(|(field, v)| match v.as_array().map(Vec::as_slice) {
                Some([op, value]) => equal(field.as_str(), op, value),
                _ => Ok((field.clone(), v.clone())),
            })
            .collect(),
        Value::Array(items) => items
            .iter()
            .map(|item| match item.as_array().map(Vec::as_slice) {
                Some([Value::String(field), op, value]) => equal(field.as_str(), op, value),
                Some([Value::String(dt), Value::String(field), op, value]) if dt == doctype => {
                    equal(field.as_str(), op, value)
                }
                _ => Err(Error::validation(format!("Filter tidak didukung: {item}"))),
            })
            .collect(),
        other => Err(Error::validation(format!("Filter tidak didukung: {other}"))),
    }
}

/// Kolom tabel `meta`: kolom standar, kolom anak atau kolom opsional, lalu field DocType.
fn all_columns(meta: &DocType) -> Vec<String> {
    let extra: &[&str] = if meta.istable {
        CHILD_TABLE_COLUMNS
    } else {
        OPTIONAL_COLUMNS
    };
    DEFAULT_COLUMNS
        .iter()
        .chain(extra)
        .map(|c| (*c).to_string())
        .chain(columns(meta).map(|f| f.fieldname.clone()))
        .collect()
}

/// Nama kolom dari `field`, `` `field` `` atau `` `tab<DocType>`.`field` ``; error bila bukan kolom tabel.
fn column(meta: &DocType, cols: &[String], field: &str) -> Result<String> {
    let bare = field.replace('`', "");
    let prefix = format!("tab{}.", meta.name);
    let name = bare.strip_prefix(&prefix).unwrap_or(&bare).trim();
    if cols.iter().any(|c| c == name) {
        Ok(name.to_string())
    } else {
        Err(Error::validation(format!(
            "Field not permitted in query: {field}"
        )))
    }
}

/// Nilai filter untuk field bilangan bulat diubah ke angka (`"1"` sama dengan `1`, seperti di SQL).
fn filter_value(meta: &DocType, field: &str, value: Value) -> Value {
    let int_like = matches!(field, "docstatus" | "idx")
        || meta.fields.iter().any(|f| {
            f.fieldname == field
                && matches!(
                    f.fieldtype,
                    FieldType::Int | FieldType::LongInt | FieldType::Check
                )
        });
    match value {
        Value::Null => Value::Null,
        v if int_like => Value::from(num::cint(&v, 0)),
        v => v,
    }
}

/// Urutan dua nilai seperti SQL: null paling kecil, kolom bilangan dibandingkan sebagai angka.
fn compare(numeric: bool, a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::Null, Value::Null) => Ordering::Equal,
        (Value::Null, _) => Ordering::Less,
        (_, Value::Null) => Ordering::Greater,
        _ if numeric => num::flt(a).cmp(&num::flt(b)),
        (Value::String(x), Value::String(y)) => x.cmp(y),
        _ => a.to_string().cmp(&b.to_string()),
    }
}

/// `field [asc|desc]` dipisah koma -> (kolom, menurun, bilangan).
fn sort_keys(meta: &DocType, cols: &[String], order_by: &str) -> Result<Vec<(String, bool, bool)>> {
    order_by
        .split(',')
        .map(|part| {
            let words: Vec<&str> = part.split_whitespace().collect();
            let (field, desc) = match words[..] {
                [field] => (field, false),
                [field, dir] if dir.eq_ignore_ascii_case("asc") => (field, false),
                [field, dir] if dir.eq_ignore_ascii_case("desc") => (field, true),
                _ => {
                    return Err(Error::validation(format!("order_by tidak didukung: {part}")));
                }
            };
            let field = column(meta, cols, field)?;
            let numeric = matches!(field.as_str(), "docstatus" | "idx")
                || meta
                    .fields
                    .iter()
                    .any(|f| f.fieldname == field && f.fieldtype.is_numeric());
            Ok((field, desc, numeric))
        })
        .collect()
}

/// `GET /api/resource/<doctype>` (`frappe.get_list`): baris yang boleh dilihat user ([`permissions::get_list`]),
/// diurutkan, dipotong `limit_start`/`limit_page_length`, lalu hanya `fields` yang diambil. Field yang `permlevel`-nya
/// tidak boleh dibaca dibuang dari hasil.
pub fn list_docs(ctx: &mut Ctx<'_>, doctype: &str, args: &ListArgs) -> Result<Vec<Value>> {
    resource(ctx, doctype)?;
    let meta = ctx.doctype(doctype)?;
    let cols = all_columns(meta);
    let mut fields = Vec::new();
    for f in &args.fields {
        if f.trim() == "*" {
            fields.extend(cols.iter().cloned());
        } else {
            fields.push(column(meta, &cols, f)?);
        }
    }
    let hidden = permissions::unreadable_fields(ctx, meta)?;
    fields.retain(|f| !hidden.contains(f));
    let filters = args
        .filters
        .iter()
        .map(|(f, v)| {
            let col = column(meta, &cols, f)?;
            let v = filter_value(meta, &col, v.clone());
            Ok((col, v))
        })
        .collect::<Result<Vec<_>>>()?;
    let filters: Vec<(&str, Value)> = filters.iter().map(|(f, v)| (f.as_str(), v.clone())).collect();
    let mut rows = permissions::get_list(ctx, doctype, &filters)?;

    let default_order = format!(
        "{} {}",
        meta.sort_field
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("creation"),
        meta.sort_order
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("desc"),
    );
    let keys = sort_keys(meta, &cols, args.order_by.as_deref().unwrap_or(&default_order))?;
    rows.sort_by(|a, b| {
        keys.iter()
            .map(|(field, desc, numeric)| {
                let ord = compare(
                    *numeric,
                    a.get(field).unwrap_or(&Value::Null),
                    b.get(field).unwrap_or(&Value::Null),
                );
                if *desc { ord.reverse() } else { ord }
            })
            .find(|o| o.is_ne())
            .unwrap_or(Ordering::Equal)
    });

    let take = if args.limit_page_length == 0 {
        usize::MAX
    } else {
        args.limit_page_length
    };
    Ok(rows
        .iter()
        .skip(args.limit_start)
        .take(take)
        .map(|row| {
            let value = |f: &String| row.get(f).cloned().unwrap_or(Value::Null);
            if args.as_dict {
                Value::Object(fields.iter().map(|f| (f.clone(), value(f))).collect())
            } else {
                Value::Array(fields.iter().map(value).collect())
            }
        })
        .collect())
}
