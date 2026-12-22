//! CRUD generik per DocType untuk `/api/resource/<DocType>` (FRM-06-001). Port dari `frappe/api/v1.py`
//! (`read_doc`, `create_doc`, `update_doc`, `delete_doc`, `document_list`) dan `frappe.client.list_documents`.
//!
//! Hanya DocType yang controller-nya didaftarkan dengan [`Registry::controller`](crate::Registry::controller) yang
//! bisa diakses. DocType lain menghasilkan [`Error::NotFound`], sehingga lapisan HTTP bisa meneruskannya ke Python.
//! Hasil baca selalu disaring menurut `permlevel` ([`permissions::apply_fieldlevel_read_permissions`]).
//!
//! Daftar dokumen memakai [`query::get_list`] (operator filter, `or_filters`, alias `field as x`).
//!
//! Belum: child table langsung (`insert_child_doc`), `run_method`, `expand`/`expand_links`, `group_by`, dan field
//! berupa ekspresi SQL (`count(name)`).

use frappe_meta::serde_json::{self, Value};

use crate::conf::truthy;
use crate::document::{self, Controller, from_row, to_row};
use crate::permissions::{self, Perm};
use crate::query::{self, Filter, ListQuery};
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
    /// Filter (semua harus cocok).
    pub filters: Vec<Filter>,
    /// Filter OR.
    pub or_filters: Vec<Filter>,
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
            or_filters: Vec::new(),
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
    /// (juga `or_filters`) berupa JSON atau teks JSON, `limit` atau `limit_page_length` (bawaan 20), `limit_start`, `order_by`, dan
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
            args.filters = query::filters_from_json(doctype, &parse_json(filters))?;
        }
        if let Some(filters) = get("or_filters") {
            args.or_filters = query::filters_from_json(doctype, &parse_json(filters))?;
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

/// `GET /api/resource/<doctype>` (`frappe.get_list`): baris yang boleh dilihat user ([`permissions::get_list`]),
/// diurutkan, dipotong `limit_start`/`limit_page_length`, lalu hanya `fields` yang diambil. Field yang `permlevel`-nya
/// tidak boleh dibaca dibuang dari hasil.
pub fn list_docs(ctx: &mut Ctx<'_>, doctype: &str, args: &ListArgs) -> Result<Vec<Value>> {
    resource(ctx, doctype)?;
    let meta = ctx.doctype(doctype)?;
    let mut fields = query::projection(meta, &args.fields)?;
    let hidden = permissions::unreadable_fields(ctx, meta)?;
    fields.retain(|(column, _)| !hidden.contains(column));
    let list = ListQuery {
        fields: args.fields.clone(),
        filters: args.filters.clone(),
        or_filters: args.or_filters.clone(),
        order_by: args.order_by.clone(),
        limit_start: args.limit_start,
        limit: (args.limit_page_length > 0).then_some(args.limit_page_length),
        lock: None,
    };
    Ok(query::get_list(ctx, doctype, &list)?
        .into_iter()
        .map(|row| {
            let value = |alias: &String| row.get(alias).cloned().unwrap_or(Value::Null);
            if args.as_dict {
                Value::Object(fields.iter().map(|(_, a)| (a.clone(), value(a))).collect())
            } else {
                Value::Array(fields.iter().map(|(_, a)| value(a)).collect())
            }
        })
        .collect())
}
